"""Build a dependency chain, then read the published file in a second project."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve()
policy = """objects:
  Orders:
    source: orders.json
    key: id
    properties: {id: {}, cents: {}}
  Paid:
    sql: SELECT id, cents, 42 AS private FROM Orders WHERE cents > 0
    key: id
    properties: {id: {}, cents: {}}
    materialize: {target: output/paid.parquet}
  Totals:
    sql: WITH p AS (SELECT * FROM Paid) SELECT 1 AS id, sum(cents) AS total FROM p
    key: id
    properties: {id: {}, total: {}}
    materialize: {target: output/totals.parquet}
purposes:
  review: {reads: [Totals.*]}
"""


def run(*args, ok=True):
    p = subprocess.run([binary, *args], capture_output=True, text=True, timeout=30)
    assert (p.returncode == 0) == ok, (args, p.stdout, p.stderr)
    return p.stdout


with tempfile.TemporaryDirectory() as tmp:
    os.environ.pop("DATABASE_URL", None)
    os.environ["ONTO_DIR"] = tmp
    root = Path(tmp)
    config = root / "ontology.yaml"
    orders = root / "orders.json"
    orders.write_text('{"id":1,"cents":123}\n{"id":2,"cents":-1}\n')
    config.write_text(policy)
    assert run("build", "Totals", "--check", ok=False).count(": stale") == 2
    assert not (root / "output").exists()
    result = run("build", "Totals")
    assert result.index("Paid: built") < result.index("Totals: built")
    output = root / "output/totals.parquet"
    inode = output.stat().st_ino
    assert run("build", "Totals", "--check").count(": fresh") == 2
    assert run("build", "Totals").count(": fresh") == 2
    assert output.stat().st_ino == inode
    assert run("build", "Totals", "--full").count(": built") == 2
    config.write_text(policy.replace("sum(cents)", "sum(cents) + 1"))
    result = run("build", "Totals")
    assert "Paid: fresh" in result and "Totals: built" in result
    config.write_text(policy)
    orders.write_text('{"id":1,"cents":123}\n')
    assert run("build", "Totals", "--check", ok=False).count(": stale") == 2
    assert run("build", "Totals").count(": built") == 2
    original = output.read_bytes()
    assert original.startswith(b"PAR1") and output.stat().st_mode & 0o077 == 0
    config.write_text("""objects:
  Saved:
    source: output/totals.parquet
    key: id
    properties: {id: {}, total: {}}
purposes:
  review: {reads: [Saved.*]}
""")
    assert run("query", "review", "SELECT total FROM Saved", "--format", "csv").splitlines() == ["total", "123"]
    for invalid in [
        policy.replace("output/paid", "../paid"),
        policy.replace("output/paid", "output/totals"),
        policy.replace("FROM Orders", "FROM Totals"),
        policy.replace("sum(cents)", "sum(missing)"),
        policy.replace("sum(cents)", "sum(CAST('bad' AS BIGINT))"),
    ]:
        config.write_text(invalid)
        run("build", "Totals", ok=False)
        assert output.read_bytes() == original
    config.write_text(policy.replace("[Totals.*]", "[Totals.*, Orders.*]") + """
actions:
  Correct:
    on: Orders
    set: [cents]
    rules: ["cents > 0"]
    purposes: [review]
""")
    run("act", "review", "Correct", "1", '{"cents":456}', "invoice")
    assert run("build", "Totals", "--check", ok=False).count(": stale") == 2
    assert run("build", "Totals").count(": built") == 2
    assert run("build", "Totals", "--check").count(": fresh") == 2
    config.write_text(policy.replace("sum(cents)", "random()").replace("output/totals", "volatile"))
    assert "Totals: built" in run("build", "Totals")
    assert "Totals: stale" in run("build", "Totals", "--check", ok=False)
    config.write_text(policy)
    output.write_bytes(b"unrelated")
    run("build", "Totals", ok=False)
    assert output.read_bytes() == b"unrelated"
    output.unlink()
    output.symlink_to(orders)
    run("build", "Totals", ok=False)
    assert output.is_symlink()

    # Exercise the real AWS client against an isolated conditional HEAD/PUT endpoint.
    from http.server import BaseHTTPRequestHandler, HTTPServer
    from threading import Thread

    uploads = []

    class Bucket(BaseHTTPRequestHandler):
        def do_HEAD(self):
            assert self.path == "/example-bucket/paid.parquet"
            if not uploads:
                self.send_error(404)
                return
            size, headers = uploads[-1]
            self.send_response(200)
            self.send_header("Content-Length", str(size))
            self.send_header("Last-Modified", self.date_time_string())
            self.send_header("ETag", '"v1"')
            for key in ("x-amz-meta-onto-object", "x-amz-meta-onto-inputs"):
                self.send_header(key, headers[key])
            self.end_headers()

        def do_GET(self):
            assert self.headers["If-Match"] == '"v1"'
            self.do_HEAD()
            self.wfile.write(self.server.published)

        def do_PUT(self):
            assert self.path == "/example-bucket/paid.parquet"
            assert "Credential=writer/" in self.headers["Authorization"]
            assert self.headers["If-Match" if uploads else "If-None-Match"] == ('"v1"' if uploads else "*")
            data = self.rfile.read(int(self.headers["Content-Length"]))
            assert data.startswith(b"PAR1") and self.headers["x-amz-meta-onto-object"] == "Paid"
            if len(uploads) == 2:
                self.send_error(412)
                return
            self.server.published = data
            uploads.append((len(data), self.headers))
            self.send_response(200)
            self.send_header("ETag", '"v1"')
            self.end_headers()

    with HTTPServer(("127.0.0.1", 0), Bucket) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        os.environ.update(ONTO_BUILD_AWS_ENDPOINT=f"http://127.0.0.1:{server.server_port}",
                          ONTO_BUILD_AWS_ALLOW_HTTP="true", ONTO_BUILD_AWS_REGION="us-east-1",
                          ONTO_BUILD_AWS_ACCESS_KEY_ID="writer", ONTO_BUILD_AWS_SECRET_ACCESS_KEY="test")
        output.unlink()
        config.write_text(policy.replace("output/paid", "s3://example-bucket/paid"))
        assert run("build", "Totals").count(": built") == 2
        assert run("build", "Totals", "--check").count(": fresh") == 2
        config.write_text(config.read_text().replace("target: s3", "merge: true, target: s3"))
        orders.write_text('{"id":2,"cents":100}\n')
        checks = root / "onto.metrics.yaml"
        checks.write_text("reject: {purpose: review, assert: 'SELECT false FROM Totals'}")
        run("build", "Totals", "--verify", ok=False)
        assert len(uploads) == 1
        checks.unlink()
        run("build", "Totals", "--verify")
        assert "fresh" in run("build", "Totals", "--check")
        run("build", "Totals", "--full", ok=False)
        assert len(uploads) == 2
        server.shutdown()
    # The completion request alone must carry the signed write condition.
    from urllib.parse import urlsplit, parse_qs
    from xml.etree import ElementTree

    class Multipart(Bucket):
        def do_POST(self):
            if self.path.endswith("?uploads="):
                assert not self.headers.get("If-Match") and not self.headers.get("If-None-Match")
                assert self.headers["x-amz-meta-onto-object"] == "Paid"
                assert self.headers["x-amz-meta-onto-inputs"]
                self.server.headers = self.headers
                self.server.parts = []
                body = b"<InitiateMultipartUploadResult><UploadId>abc</UploadId></InitiateMultipartUploadResult>"
            else:
                assert self.path.endswith("?uploadId=abc")
                condition = "If-Match" if uploads else "If-None-Match"
                assert self.headers[condition] == ('"v1"' if uploads else "*")
                assert condition.lower() in self.headers["Authorization"]
                xml = ElementTree.fromstring(self.rfile.read(int(self.headers["Content-Length"])))
                assert [p.text for p in xml.iter("ETag")] == [f'"part{i+1}"' for i in range(len(self.server.parts))]
                assert len(self.server.parts) >= 2
                if self.server.failure == "conflict":
                    self.send_error(412)
                    return
                uploads.append((sum(self.server.parts), self.server.headers))
                body = b'<CompleteMultipartUploadResult><ETag>"v1"</ETag></CompleteMultipartUploadResult>'
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_PUT(self):
            query = parse_qs(urlsplit(self.path).query)
            assert query["uploadId"] == ["abc"]
            assert not self.headers.get("If-Match") and not self.headers.get("If-None-Match")
            number = int(query["partNumber"][0])
            assert number == len(self.server.parts) + 1
            n = int(self.headers["Content-Length"])
            assert 0 < n <= 8 * 1024 * 1024
            data = self.rfile.read(n)
            if number == 1:
                assert data.startswith(b"PAR1")
            if number == 2 and self.server.failure == "part":
                self.send_error(403)
                return
            self.server.parts.append(n)
            self.send_response(200)
            self.send_header("ETag", f'"part{number}"')
            self.end_headers()

        def do_DELETE(self):
            assert self.path.endswith("?uploadId=abc")
            self.server.aborts += 1
            self.send_response(204)
            self.end_headers()

    orders.write_text("".join(f'{{"id":{i},"cents":1}}\n' for i in range(1, 3200)))
    uploads.clear()
    with HTTPServer(("127.0.0.1", 0), Multipart) as server:
        server.failure = None
        server.aborts = 0
        Thread(target=server.serve_forever, daemon=True).start()
        os.environ["ONTO_BUILD_AWS_ENDPOINT"] = f"http://127.0.0.1:{server.server_port}"
        config.write_text(policy.replace("output/paid", "s3://example-bucket/paid").replace(
            "SELECT id, cents, 42 AS private FROM Orders WHERE cents > 0",
            "SELECT id, repeat(CAST(id AS VARCHAR), 1024) AS cents FROM Orders"))
        run("build", "Paid")
        assert "fresh" in run("build", "Paid", "--check")
        run("build", "Paid", "--full")
        for server.failure in ("conflict", "part"):
            run("build", "Paid", "--full", ok=False)
        assert len(uploads) == 2 and server.aborts == 2
        server.shutdown()
