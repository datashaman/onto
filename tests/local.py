"""Black-box checks for the bundled starter and loopback MCP transport."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import resource
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit
from uuid import UUID

ROOT = Path(__file__).resolve().parents[1]


@contextmanager
def serve(binary, project, *purpose, author=False, **settings):
    env = dict(PATH=os.environ["PATH"], USER="tester", ONTO_DIR=str(project), **settings)
    with tempfile.TemporaryFile(mode="w+") as log:
        with subprocess.Popen(
            ([binary, "author", *purpose] if author else [binary, "serve", "--local", *purpose]), env=env, stderr=log, stdout=subprocess.PIPE
        ) as proc:
            try:
                # Read from an independent descriptor so the child keeps appending.
                end = time.monotonic() + 20
                while True:
                    output = os.pread(log.fileno(), 65536, 0).decode()
                    if "listening on" in output:
                        break
                    assert proc.poll() is None and time.monotonic() < end, output
                    time.sleep(0.025)
                url = re.search(r"(?:Explorer|Author)\s+(http://\S+/)", output)[1]
                token_file = Path(re.search(r"cat '(.+)'\)", output)[1])
                assert token_file.stat().st_mode & 0o777 == 0o600
                assert token_file.parent.stat().st_mode & 0o777 == 0o700
                assert not token_file.is_relative_to(project.resolve())
                token = token_file.read_text()
                assert len(token) >= 32 and token not in output
                yield url, token, output, proc
            finally:
                proc.terminate()
                proc.wait(timeout=10)
            assert proc.returncode == 0 and not token_file.exists() and not proc.stdout.read()
            log.seek(0)
            output = log.read()
            assert token not in output and "private-555" not in output


def exercise(binary, project, playground=False, temporal=False, reconcile=False, sheet_review=None, upgrade=None, **store):
    def cli(*args, fail=False, **settings):
        p = subprocess.run(
            [binary, *args],
            env=dict(PATH=os.environ["PATH"], ONTO_DIR=str(project), **settings),
            capture_output=True,
            text=True,
            timeout=15,
        )
        assert bool(p.returncode) == fail and "panicked" not in p.stderr, p
        return p.stderr if fail else p.stdout

    def request(
        method="initialize",
        params=None,
        status=200,
        *,
        credential=None,
        session=None,
        extra=(),
        path="/mcp",
        verb="POST",
    ):
        addr = urlsplit(url)
        c = http.client.HTTPConnection(addr.hostname, addr.port, timeout=8)
        body = (
            json.dumps(dict(id=1, method=method, jsonrpc="2.0", params=params or {})).encode()
            if verb == "POST"
            else b""
        )
        c.putrequest(verb, path, skip_host=any(k == "Host" for k, _ in extra))
        c.putheader("Content-Length", str(len(body)))
        c.putheader("Content-Type", "application/json")
        if credential != "":
            c.putheader("Authorization", "Bearer " + (credential or token))
        if session:
            c.putheader("Mcp-Session-Id", session)
        for k, v in extra:
            c.putheader(k, v)
        c.endheaders(body)
        response = c.getresponse()
        data = response.read()
        if status is None:
            return response.status
        assert response.status == status, (response.status, status, method)
        assert b"private-555" not in data and token.encode() not in data
        if path == "/mcp" and status != 403:
            UUID(response.headers["Onto-Request-Id"])
        if verb == "GET" and status == 200:
            assert (
                response.headers["Cache-Control"] == "no-store"
                and "frame-ancestors 'none'" in response.headers["Content-Security-Policy"]
            )
            return data
        if status == 200:
            if method == "initialize":
                return response.headers["Mcp-Session-Id"]
            return json.loads(data)["result"]

    def call(name, status=200, **args):
        return request("tools/call", dict(name=name, arguments=args), status, session=sid)

    if sheet_review:
        with serve(binary, project, "local", **store) as (url, token, _, _):
            sid = request()
            draft = call("reconcile_preview", object="orders", key="001", field="amount",
                         snapshot=sheet_review, decision="accept", action="Correct", reason="upstream fixed")
            preview = draft["structuredContent"]
            assert preview["status"] == "ready", preview
            result = call("reconcile_confirm", preview_id=preview["preview_id"])
            assert result["structuredContent"]["status"] == "recorded", result
        return

    if reconcile:
        def run(*args, **kw):
            return cli(*args, **store, **kw).strip()

        def snapshot():
            return run("snapshot", "create")

        def price(key, *args):
            return json.loads(run("get", "local", "Listing", key, *args))["price"]

        def correct(key, value):
            return run("act", "local", "CorrectPrice", key, json.dumps({"price": value}), "private edit")

        def pending(*args):
            return json.loads(run("conflicts", "local", *args))

        def read(name, **args):
            result = call(name, **args)
            assert not result["isError"], result
            return json.loads(result["content"][0]["text"])

        def decision(session, method, **args):
            params = dict(name="reconcile_" + method, arguments=args)
            return request("tools/call", params, session=session)["structuredContent"]

        def preview(session, choice, **kwargs):
            return decision(session, "preview", **record, snapshot=version, decision=choice,
                            action="CorrectPrice", reason="private review", field="price", **kwargs)

        def confirm(session, draft):
            return decision(session, "confirm", preview_id=draft["preview_id"])

        cli("init", "--playground")
        csv = project / "data/Listing.csv"
        original = csv.read_text()
        config = project / "ontology.yaml"
        items = project / "items.json"
        second = json.dumps(dict(id=2, amount=5, enabled=True, label="second", secret="two", parent=1)) + "\n"
        items.write_text(json.dumps(dict(id=1, amount=0, enabled=True, label="001", secret="one", parent=2)) + "\n" + second)
        config.write_text(config.read_text().replace("purposes:", """  Item:
    source: items.json
    key: id
    properties: {id: {}, amount: {}, enabled: {}, label: {}, secret: {tags: [identifier]}, parent: {}}
    links: {related: {to: Item, via: parent}}
  Totals:
    sql: SELECT 1 AS id, sum(amount) AS total FROM item
    key: id
    properties: {id: {}, total: {}}
purposes:
  nokey: {reads: [Item.label]}""", 1).replace("  local:", """  masked: {reads: [Listing.listing_id]}
  readonly: {reads: [Listing.*]}
  local:""").replace("Agent.name]", "Agent.name, Item.*, Totals.*]") + """
  Move: {on: Item, set: [parent], purposes: [local]}
  CorrectItem: {on: Item, set: [amount, enabled, label, secret], purposes: [local]}
  Adjust: {on: Item, set: [amount], purposes: [local], rules: ["amount > 0"]}
  Restore: {on: Item, set: [amount], purposes: [local], rules: ["enabled"]}
""")
        correct("4", "170000")
        initial = snapshot()
        unknown = pending()["items"][0]
        assert unknown["baseline"] is None and unknown["matches"] and "previous" not in unknown
        for key in ("1", "2", "3", "4"):
            correct(key, "124000")
            correct(key, "125000")
        assert pending()["total"] == 0
        csv.write_text(original.replace("120000", "125000"))
        assert pending()["status"] == "outdated"
        snapshot()
        assert pending()["items"][0]["matches"]
        csv.write_text(original.replace("170000", "170001"))
        snapshot()
        assert [r["key"] for r in pending()["items"]] == ["4"]
        correct("4", "170002")
        changed = csv.read_text().replace("120000", "130000").replace("150000", "130000").replace("165000", "130000")
        csv.write_text(changed)
        snapshot()
        version = snapshot()
        assert pending()["total"] == 3
        assert json.loads(run("conflicts", "masked"))["total"] == 0
        assert json.loads(run("conflicts", "readonly"))["items"][0]["actions"] == []
        for key, choice, expected in [("1", "keep", "125000"), ("2", "accept", "130000"), ("3", "replace", "0135000")]:
            record = dict(object="Listing", key=key)
            with serve(binary, project, "local", **store) as (url, token, _, _):
                sid = request()
                other = request()
                review = read("conflicts", **record)["items"][0]
                assert review["baseline"] == initial and review["snapshot"] == version
                assert review["source"] == "130000" and review["correction"] == "125000"
                assert preview(sid, "replace", value="125000")["status"] == "use_keep"
                assert preview(sid, "replace", value="130000")["status"] == "use_accept"
                assert preview(sid, "replace", value="-1")["status"] == "rejected"
                draft = preview(sid, choice, **({"value": expected} if choice == "replace" else {}))
                assert draft["status"] == "ready", draft
                assert confirm(other, draft)["status"] == "unavailable"
                call("reconcile_confirm", 403, preview_id=draft["preview_id"], value="123")
                competing = preview(other, "accept")
                receipt = confirm(sid, draft)
                assert receipt["status"] == "recorded", receipt
                assert confirm(sid, draft)["status"] == "unavailable"
                assert confirm(other, competing)["status"] == "conflict"
                timeline = read("timeline", **record)
                assert timeline["entries"][0]["decision"] == choice and "undo" not in timeline
                assert "private review" not in str(timeline)
            assert price(key) == expected and price(key, "--at", version) == "125000"
            assert price(key, "--at", receipt["version"]) == expected
            history = json.loads(run("history", "Listing", key))
            assert len(history) == 3 and history[-1]["decision_id"] == receipt["version"]
            assert history[-1]["original"] == history[1]["id"] and history[-1]["reason"] == "private review"
            assert not pending("Listing", key)["items"] and csv.read_text() == changed
        events = [json.loads(line) for line in run("events", "--after", version).splitlines()]
        assert [e["kind"] for e in events] == ["keep", "accept", "replace"]
        assert "private" not in str(events)
        if upgrade:
            upgrade(project, version, events[-1]["cursor"], store)
            return
        csv.write_text(changed.replace("130000", "140000"))
        version = snapshot()
        assert price("2") == "140000" and "140000" in run("query", "local", "SELECT price FROM listing WHERE listing_id='2'")
        assert [(r["key"], r["previous"]) for r in pending()["items"]] == [("1", "130000"), ("3", "130000")]
        with serve(binary, project, "local", **store) as (url, token, _, _):
            sid = request()
            draft = preview(sid, "keep")
            version = snapshot()
            assert confirm(sid, draft)["status"] == "conflict"
            draft = preview(sid, "replace", value="155000")
            correct("3", "150000")
            assert confirm(sid, draft)["status"] == "conflict"
            record["key"] = "1"
            draft = preview(sid, "accept")
            csv.write_text(changed.replace("130000", "0"))
            assert confirm(sid, draft)["status"] == "conflict"
            correct("2", "123000")
            version = snapshot()
            assert preview(sid, "accept")["status"] == "rejected"
            assert pending("Listing", "2")["items"][0]["baseline"] is None
            csv.write_text(changed.replace("130000", "160000"))
            version = snapshot()
            left, right = request(), request()
            a, b = preview(left, "keep"), preview(right, "accept")
            with ThreadPoolExecutor(2) as pool:
                futures = [pool.submit(confirm, left, a), pool.submit(confirm, right, b)]
                assert sorted(job.result()["status"] for job in futures) == ["conflict", "recorded"]
        # A single multi-field edit. Only the selected field follows the source after release.
        def item(key, *args):
            return json.loads(run("get", "local", "Item", key, *args))

        draft_fields = dict(amount=8, enabled=True, label="009", secret="private-555")
        run("act", "local", "CorrectItem", "1", json.dumps(draft_fields), "original")
        updated = dict(id=1, amount=None, enabled=False, label="", secret="private-555", parent=2)
        items.write_text(json.dumps(updated) + "\n" + second)
        version = snapshot()
        with serve(binary, project, "local", **store) as (url, token, _, _):
            sid = request()
            record = dict(object="Item", key="1")
            reviews = read("conflicts", **record)
            fields = {r["field"]: r for r in reviews["items"]}
            assert set(fields) == {"amount", "enabled", "label"} and reviews["total"] == 3
            assert fields["amount"]["source"] is None and fields["amount"]["previous"] == "0"
            assert fields["enabled"]["source"] == "false" and fields["label"]["source"] == ""
            assert fields["label"]["actions"] == [] and fields["label"]["correction"] == "009"
            assert fields["amount"]["actions"] == ["Adjust", "Restore"]
            params = dict(**record, snapshot=version, decision="accept", reason="supplier", field="amount")
            assert decision(sid, "preview", action="CorrectItem", **params)["status"] == "unavailable"
            assert decision(sid, "preview", action="Adjust", **params)["status"] == "rejected"
            draft = decision(sid, "preview", action="Restore", **params)
            assert draft["result"] is None
            released = confirm(sid, draft)["version"]
            assert read("conflicts", **record)["total"] == 2
            assert read("get_at", **record, version=released).get("amount") is None
        for at, amount, total in [(version, 8, 13), (released, None, 5)]:
            at_args = ("--at", at)
            row = item("1", *at_args)
            assert row.get("amount") == amount and row["enabled"] and row["label"] == "009"
            assert item("2", *at_args)["related"].get("amount") == amount
            assert json.loads(run("get", "local", "Totals", "1", *at_args))["total"] == total
        assert json.loads(run("conflicts", "nokey", "Item", "1"))["total"] == 0
        assert "private-555" not in str(pending())
        updated["amount"] = 6
        items.write_text(json.dumps(updated) + "\n" + second)
        snapshot()
        assert item("1")["amount"] == 6
        run("act", "local", "Restore", "1", '{"amount":0}', "later edit")
        assert item("1")["amount"] == 0
        # Use the same declared link for both directions at each edit cut.
        moved = run("act", "local", "Move", "1", '{"parent":1}', "move").split()[-1]
        updated["parent"] = 1
        items.write_text(json.dumps(updated) + "\n" + second)
        version = snapshot()
        with serve(binary, project, "local", **store) as (url, token, _, _):
            sid = request()
            link = dict(source="Item", link="related")
            def related(key, **at):
                return [r["id"] for r in read("incoming", **link, key=key, **at)["rows"]]
            assert related("1", version=released) == ["2"]
            assert related("2", version=released) == ["1"]
            assert related("1", version=moved) == ["1", "2"] and not related("2", version=moved)
            draft = decision(sid, "preview", object="Item", key="1", action="Move", field="parent",
                             reason="release", snapshot=version, decision="accept")
            accepted = confirm(sid, draft)["version"]
            updated["parent"] = 2
            items.write_text(json.dumps(updated) + "\n" + second)
            snapshot()
            assert related("1", version=accepted) == ["1", "2"] and not related("2", version=accepted)
            assert related("1") == ["2"] and related("2") == ["1"]
            assert item("1")["related"]["id"] == 2 and item("1", "--at", moved)["related"]["id"] == 1
            assert call("incoming", **link, key="missing")["isError"]
            assert call("incoming", **link, key="1", version="missing")["isError"]
            assert call("incoming", **link, key="1", offset=-1)["isError"]
            call("incoming", 403, **link, key="1", justification="forged")
        # Pagination counts only visible differences. A stale draft must never publish.
        for i in range(1, 13):
            correct(str(i), "123456")
        rows = csv.read_text().splitlines()
        csv.write_text(rows[0] + "\n" + "".join(f"{i},123457,7\n" for i in range(1, 13)))
        version = snapshot()
        with serve(binary, project, "masked", **store) as (url, token, _, _):
            sid = request()
            assert read("conflicts") == dict(status="current", purpose="masked", items=[], total=0, next=None)
        with serve(binary, project, "local", **store) as (url, token, _, _):
            sid = request()
            first = read("conflicts")
            last = read("conflicts", offset=str(first["next"]))
            assert first["total"] == 14 and last["next"] is None and len(last["items"]) == 4
            record = dict(object="Listing", key="1")
            draft = preview(sid, "accept")
            call("cancel_preview")
            assert confirm(sid, draft)["status"] == "unavailable"
            if not store:
                # Fail the last insert after the release and version have been written.
                with closing(sqlite3.connect(project / ".onto/edits.sqlite")) as db:
                    db.execute("CREATE TRIGGER fail BEFORE INSERT ON onto_decisions BEGIN SELECT RAISE(ABORT,'test'); END;")
                    draft = preview(sid, "accept")
                    call("reconcile_confirm", 503, preview_id=draft["preview_id"])
                    assert price("1") == "123456" and not run("events", "--after", version)
                    db.execute("DROP TRIGGER fail")
            draft = preview(sid, "keep")
            with ThreadPoolExecutor(2) as pool:
                capture = pool.submit(snapshot)
                race = pool.submit(confirm, sid, draft)
                version = capture.result()
                assert race.result()["status"] in ("conflict", "recorded")
            assert not run("events", "--after", version)
            record["key"] = "2"
            draft = preview(sid, "replace", value="123459")
            with ThreadPoolExecutor(2) as pool:
                editor = pool.submit(correct, "2", "123458")
                race = pool.submit(confirm, sid, draft)
                result = race.result()
                try:
                    editor.result()
                except AssertionError as error:
                    assert "record changed, reread before editing" in str(error) and result["status"] == "recorded", error
            assert price("2") in ("123458", "123459")
            record["key"] = "3"
            draft = preview(sid, "accept")
            before = run("history", "Listing", "3")
            yaml = config.read_text()
            config.write_text(yaml.replace("Listing.price, ", ""))
            assert confirm(sid, draft)["status"] == "unavailable"
            config.write_text(yaml)
            assert run("history", "Listing", "3") == before
            source = csv.read_bytes()
            blob = project / ".onto/versions" / hashlib.sha256(source).hexdigest()
            draft = preview(sid, "accept")
            blob.chmod(0o600)
            blob.write_bytes(b"corrupt")
            assert confirm(sid, draft)["status"] == "unavailable"
            assert read("conflicts")["status"] == "unavailable"
            assert call("incoming", source="Listing", link="agent", key="7", version=version)["isError"]
            blob.write_bytes(source)
            blob.chmod(0o400)
            csv.write_bytes(source + b"1,123457,7\n")
            run("snapshot", "create", fail=True)
            assert read("conflicts")["status"] == "outdated"
            csv.write_bytes(source.replace(b"3,123457,7\n", b""))
            snapshot()
            assert read("conflicts", **record)["status"] == "unavailable"
            csv.write_bytes(source)
            run("snapshot", "create", fail=True)
            assert read("conflicts", **record)["status"] == "unavailable"
        print("Source reconciliation, replay and competing decisions passed")
        return

    if temporal:
        def run(*args, **kw):
            return cli(*args, **store, **kw).strip()

        def events(*args):
            return [json.loads(line) for line in run("events", *args).splitlines()]

        def get(version):
            return json.loads(run("get", "local", "Listing", "1", "--at", version))

        def correction(price):
            return run("act", "local", "CorrectPrice", "1", json.dumps({"price": price}), "private reason")

        def compare(start, end):
            return json.loads(run("changes", "local", "Listing", "1", "--from", start, "--to", end))

        cli("init", "--playground")
        csv = project / "data/Listing.csv"
        original = csv.read_bytes()
        a = run("snapshot", "create")
        with serve(binary, project, **store) as (url, token, _, _):
            sid = request()

            def change(name, **args):
                return call(name, **args)["structuredContent"]

            def confirm(p):
                return change("confirm_CorrectPrice", preview_id=p["preview_id"])

            def save(price):
                p = change("preview_CorrectPrice", key="1", price=price, reason="correct")
                return confirm(p)["version"]

            b, c = save("125000"), save("130000")
            record = dict(object="Listing", key="1")
            assert change("undo_preview", **record, version=b, reason="stale")["status"] == "unavailable"
            undo = change("undo_preview", **record, version=c, reason="restore")
            assert undo["changes"]["price"] == {"before": "130000", "after": "125000"}
            d = confirm(undo)["version"]
            assert confirm(undo)["status"] == "unavailable"
            assert call("get_at", **record, version=b)["isError"] is False
            assert "private reason" not in str(call("timeline", **record))
        assert [get(v)["price"] for v in [a,b,c,d]] == ["120000","125000","130000","125000"]
        assert csv.read_bytes() == original
        history = json.loads(run("history", "Listing", "1"))
        assert len(history) == 3 and history[-1]["compensates"] == c
        assert [e["cursor"] for e in events()] == [a,b,c,d]
        assert events("--after",b) == events()[2:]
        # Read the backlog, race distinct writes with a snapshot, then disconnect and resume.
        import select
        with subprocess.Popen(
            [binary,"events","--after",b,"--follow"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=dict(PATH=os.environ["PATH"], ONTO_DIR=str(project), **store), bufsize=0
        ) as feed:
            def line():
                assert select.select([feed.stdout],[],[],10)[0]
                return json.loads(feed.stdout.readline())
            try:
                assert [line()["cursor"],line()["cursor"]] == [c,d]
                with ThreadPoolExecutor() as pool:
                    snap = pool.submit(run,"snapshot","create")
                    jobs = [pool.submit(run,"act","local","CorrectPrice",key,'{"price":"133000"}',"race")
                            for key in ("2","3")]
                    handles = {snap.result(), *(j.result().split()[-1] for j in jobs)}
                received = [line(),line()]
            finally:
                feed.terminate()
                feed.wait(timeout=5)
        resumed = received + events("--after",received[-1]["cursor"])
        assert resumed == events("--after",d) and {r["cursor"] for r in resumed} == handles
        run("events","--after","invalid",fail=True)
        assert "130000" in run("query","local","SELECT price FROM listing","--at",c)
        assert compare(a,c)["effective"]["price"]["after"] == "130000"
        csv.write_bytes(original.replace(b"120000", b"166000"))
        assert "uncovered" in correction("140000")
        gap = events()[-1]
        assert gap["kind"] == "gap" and "version" not in gap
        run("get","local","Listing","1","--at",gap["cursor"],fail=True)
        assert get(a)["price"] == "120000"
        e = run("snapshot","create")
        assert not compare(d,e)["complete"] and get(e)["price"] == "140000"
        assert compare(d,e)["source"]["price"]["after"] == "166000"
        config = project / "ontology.yaml"
        yaml = config.read_text()
        config.write_text(yaml.replace("Listing.price, ", ""))
        assert "price" not in get(c) and not compare(a,c)["effective"]
        with serve(binary, project, **store) as (url, token, _, _):
            sid = request()
            page = json.loads(call("timeline", **record)["content"][0]["text"])
            assert [r["version"] for r in page["entries"]] == [a], page
        config.write_text(yaml)
        rows = csv.read_bytes().splitlines(keepends=True)
        csv.write_bytes(b"".join(rows[:1]+rows[2:]))
        removed = run("snapshot","create")
        assert compare(e,removed)["status"] == "removed"
        csv.write_bytes(original)
        run("snapshot","create",fail=True)
        assert events()[-1]["cursor"] == removed
        assert json.loads(run("get","local","Listing","1"))["price"] == "120000"
        run("act","local","CorrectPrice","1",'{"price":"145000"}',"reused",fail=True)
        assert all(set(r) <= {"kind","time","event_id","cursor","version","covered","action","object"} for r in events())
        blob = project / ".onto/versions" / hashlib.sha256(original).hexdigest()
        blob.chmod(0o600)
        blob.write_bytes(b"corrupt")
        run("get","local","Listing","1","--at",a,fail=True)
        versions = project / ".onto/versions"
        versions.rename(project / "offline")
        assert "uncovered" in run("act","local","CorrectPrice","2",'{"price":"154000"}',"offline")
        assert json.loads(run("get","local","Listing","2"))["price"] == "154000"
        print("Snapshot replay, compensation, coverage, policy, deletion and corruption passed")
        return

    if playground:
        cli("init", "--playground")
        cli("test")
        csv = project / "data/Listing.csv"
        original = csv.read_bytes()

        def preview(session, price="125000", reason="correction"):
            args = dict(name="preview_CorrectPrice", arguments=dict(price=price, key="1", reason=reason))
            return request("tools/call", args, session=session)["structuredContent"]

        def confirm(session, proposal):
            args = dict(name="confirm_CorrectPrice", arguments=dict(preview_id=proposal["preview_id"]))
            return request("tools/call", args, session=session)["structuredContent"]["status"]

        def history():
            return json.loads(cli("history", "Listing", "1", **store))

        with serve(binary, project, **store) as (url, token, output, _):
            sid, other = request(), request()
            for price in ("0", "-1", "1.5", "junk", "999999999999999999999999", "100000000"):
                rejected = preview(sid, price)
                assert rejected["status"] == "rejected" and "preview_id" not in rejected, rejected
            assert rejected["checks"] == ["passed", "failed"]
            assert preview(sid, reason="  ")["status"] == "rejected"
            assert preview(sid, "120000")["status"] == "unchanged"
            first = preview(sid)
            assert first["changes"] == {"price": {"before": "120000", "after": "125000"}}, first
            assert confirm(other, first) == "unavailable"
            call("confirm_CorrectPrice", 403, preview_id=first["preview_id"], price="222")
            preview(sid, "-1")
            assert confirm(sid, first) == "unavailable" and not history()
            stale = preview(sid)
            csv.write_bytes(original.replace(b"120000", b"130000"))
            assert confirm(sid, stale) == "conflict"
            csv.write_bytes(original)
            with ThreadPoolExecutor() as pool:
                one = preview(sid)
                assert sorted(pool.map(lambda _: confirm(sid, one), range(2))) == ["recorded", "unavailable"]
                assert len(history()) == 1
                left, right = preview(sid, "130000"), preview(other, "140000")
                assert sorted(pool.map(confirm, [sid, other], [left, right])) == ["conflict", "recorded"]
            assert len(history()) == 2
            stale = preview(sid, "180000")
            for value in ("155000", stale["changes"]["price"]["before"]):
                cli("act", "local", "CorrectPrice", "1", json.dumps({"price": value}), "cli", **store)
            assert confirm(sid, stale) == "conflict"
            expired = preview(sid, "180000")
            request(session=sid, verb="DELETE", status=204)
            assert confirm(other, expired) == "unavailable"
        with serve(binary, project, **store) as (url, token, _, _):
            sid = request()
            assert confirm(sid, expired) == "unavailable"
            assert len(history()) == 4 and csv.read_bytes() == original
        config = project / "ontology.yaml"
        yaml = config.read_text()
        for restricted in (
            yaml.replace("Listing.price, ", ""),
            yaml.replace("listing_id: {}", "listing_id: {tags: [identifier]}"),
            yaml.replace("price: {}", "price: {tags: [identifier]}"),
        ):
            config.write_text(restricted)
            with serve(binary, project, **store) as (url, token, output, _):
                sid = request()
                assert "act_CorrectPrice" in output and "preview_CorrectPrice" not in output
                call("preview_CorrectPrice", 403, key="1", price="155000", reason="test")
                call("confirm_CorrectPrice", 403, preview_id=expired["preview_id"])
        assert len(history()) == 4
        print("Playground validation, session binding, replay and competing edits passed")
        return

    cli("init", fail=True, DATABASE_URL="invalid")
    assert not list(project.iterdir())
    (project / ".hidden").symlink_to("missing")
    cli("init", fail=True)
    assert len(list(project.iterdir())) == 1
    (project / ".hidden").unlink()
    # Allow both CSVs to finish and force a short write in ontology.yaml.
    def fail_write():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (100, 100))

    failed = subprocess.run([binary, "init"], cwd=project, env={}, capture_output=True, preexec_fn=fail_write)
    assert failed.returncode != 0 and b"Agent.csv" in failed.stdout and not list(project.iterdir())
    cli("init")

    def snapshot():
        return {p: p.read_bytes() for p in project.rglob("*") if p.is_file()}

    before = snapshot()
    cli("init", fail=True)
    assert snapshot() == before
    cli("test")
    assert "cannot open edit store" in cli("serve", "--local", fail=True, DATABASE_URL="invalid")
    agent = project / "data/Agent.csv"
    agent.write_bytes(before[agent].replace(b"phone", b"missing"))
    cli("serve", "--local", fail=True)
    agent.write_bytes(before[agent])
    cli("doctor")
    assert json.loads(cli("get", "local", "Listing", "1"))["agent"] == {"agent_id": "7", "name": "Ana Pop"}
    assert "--local" in cli("serve", fail=True)
    cli("serve", "--local", "owner", fail=True)
    for bad in ["localhost:0", "0.0.0.0:0", "[::]:0", "192.168.0.1:0"]:
        cli("serve", "--local", fail=True, ONTO_LISTEN=bad)
    config = project / "ontology.yaml"
    yaml = config.read_text()
    listing = project / "data/Listing.csv"
    link = dict(source="Listing", link="agent", key="7")
    for field in ("Listing.listing_id", "Listing.agent_id", "Agent.agent_id"):
        obj, prop = field.split(".")
        start = yaml.index(f"  {obj}:")
        protected = yaml[:start] + yaml[start:].replace(prop + ": {}", prop + ": {tags: [identifier]}", 1)
        for restricted in (protected, yaml.replace(field + ", ", "")):
            config.write_text(restricted)
            with serve(binary, project) as (url, token, _, _):
                sid = request()
                desc = json.loads(call("describe")["content"][0]["text"])
                visible = restricted == protected or field == "Listing.listing_id"
                assert ("links" in desc["objects"]["Listing"]) == visible
                assert call("incoming", **link)["isError"]
                assert call("incoming", **link) == call("incoming", source="Listing", link="missing", key="x")
    config.write_text(yaml)
    with serve(binary, project) as (url, token, _, _):
        sid = request()
        call("compare", 403)
        call("incoming", 403, **link, sql="SELECT 1")
        assert json.loads(call("describe")["content"][0]["text"])["objects"]["Listing"]["links"]["agent"]["via"] == "agent_id"
        unusual = "007'%_<tag>"
        listing.write_bytes(before[listing] + f"003,0000,{unusual}\n".encode())
        agent.write_bytes(before[agent] + f"{unusual},Other,hidden\n".encode())
        page = call("incoming", source="Listing", link="agent", key=unusual)
        assert json.loads(page["content"][0]["text"]) == {
            "next": None, "rows": [dict(listing_id="003", price="0000", agent_id=unusual)]
        }
        agent.write_bytes(before[agent])
        listing.write_bytes(before[listing] + b"1,123456,8\n")
        assert call("incoming", **link)["isError"]
        listing.write_bytes(before[listing])
        agent.write_bytes(before[agent] + b"7,Other,hidden\n")
        assert call("incoming", **link)["isError"]
        agent.write_bytes(before[agent])
    with serve(binary, project, ONTO_MAX_RESULT_ROWS="1") as (url, token, output, proc):
        assert "Edits     disabled" in output
        cli("serve", "--local", fail=True, ONTO_LISTEN=urlsplit(url).netloc)
        assert b"Listing" not in request(verb="GET", path="/", credential="")
        for path in ("/approvals", "/metrics", "/.well-known/oauth-protected-resource/mcp", "/ontology.yaml"):
            request(path=path, verb="GET", status=404)
        for credential in ("", "wrong"):
            request(credential=credential, status=401)
        request(extra=[("Authorization", "Bearer " + token)], status=401)
        for extra in [
            [("Host", "other.test")],
            [("Origin", "null")],
            [("Origin", "https://other.test")],
            [("Origin", url[:-1])] * 2,
            [("X-Purpose", "owner")],
        ]:
            request(extra=extra, status=403)
        sid = request(extra=[("Origin", url[:-1])])
        request("ping", session=sid, credential="", status=401)
        request("ping", session=sid, params=dict(purpose="owner"), status=403)
        assert "phone" not in str(call("describe"))
        assert call("incoming", **link)["_meta"]["onto/limit"] == "result_rows"
        row = call("get", object="Listing", key="1", justification="test")
        assert json.loads(row["content"][0]["text"])["agent"]["name"] == "Ana Pop"
        assert call("query", sql="SELECT * FROM listing")["_meta"]["onto/limit"] == "result_rows"
        assert call("query", sql="SELECT price FROM listing LIMIT 0")["content"][0]["text"] == "No rows returned."
        page = 'SELECT CAST("listing_id" AS VARCHAR) AS c0 FROM "listing" ORDER BY "listing"."listing_id" LIMIT 11'
        assert json.loads(call("query", sql=page + " OFFSET 1", format="json")["content"][0]["text"]) == [{"c0": "2"}]
        assert json.loads(call("query", sql=page + " OFFSET 2", format="json")["content"][0]["text"]) == []
        assert call("query", sql=page, format="json")["_meta"]["onto/limit"] == "result_rows"
        assert call("query", sql="EXPLAIN SELECT * FROM listing")["isError"]
        call("act_CorrectPrice", 403)
        proc.send_signal(signal.SIGHUP)
        request("ping", session=sid)
        request(verb="DELETE", session=sid, credential="", status=401)
        request(verb="DELETE", session=sid, status=204)
        request("ping", session=sid, status=403)
        previous = token
    with serve(binary, project, ONTO_LISTEN="[::1]:0") as (url, token, _, _):
        request(credential=previous, status=401)
        request("ping", session=sid, status=403)
        request()
    with serve(binary, project, ONTO_MAX_RESULT_BYTES="1024", ONTO_QUERY_MEMORY_MIB="16") as (url, token, _, _):
        sid = request()
        assert call("query", sql="SELECT repeat('x', 1200)")["_meta"]["onto/limit"] == "result_bytes"
        assert call("query", sql="SELECT repeat('x', 18000000)")["_meta"]["onto/limit"] == "memory"
        original = listing.read_bytes()
        try:
            listing.write_bytes(original + (b"4," + b"1" * 128 + b",7\n") * 140000)
            assert "140002" in call("query", sql="SELECT count(price) FROM listing")["content"][0]["text"]
            listing.write_bytes(original + b'4,"' + (b"x" * 999 + b"\n") * 9000 + b'",7\n')
            assert call("query", sql="SELECT price FROM listing LIMIT 1")["_meta"]["onto/limit"] == "memory"
        finally:
            listing.write_bytes(original)
    with serve(binary, project, ONTO_QUERY_TIMEOUT_MS="500") as (url, token, _, _):
        sid = request()
        with closing(sqlite3.connect(project / ".onto/edits.sqlite")) as db:
            db.execute("BEGIN EXCLUSIVE")
            assert call("get", object="Listing", key="1")["_meta"]["onto/limit"] == "deadline"
    (project / "ontology.yaml").unlink()
    cli("init", "./data", "Listing=listing_id", "Agent=agent_id")
    with serve(binary, project) as (url, token, _, _):
        sid = request()
        assert not json.loads(call("describe")["content"][0]["text"])["objects"]
    (project / "data/Agent.csv").unlink()
    cli("serve", "--local", fail=True)
    shutil.copy(ROOT / "deploy/ontology.yaml", project / "ontology.yaml")
    assert "shared" in cli("serve", "--local", fail=True)
    shutil.rmtree(project)
    shutil.copytree(ROOT / "examples/listings", project, ignore=shutil.ignore_patterns(".onto"))
    assert "listing-maintenance" in cli("serve", "--local", fail=True)
    with serve(binary, project, "listing-maintenance", ONTO_MAX_IN_FLIGHT="1") as (url, token, output, proc):
        sid = request()
        assert "Edits     enabled" in output and "act_CorrectPrice" in output
        derived = call("incoming", source="StreetStats", link="street", key="10")
        assert json.loads(derived["content"][0]["text"])["rows"][0]["street_id"] == "10"
        assert "phone" not in str(call("get", object="Agent", key="100", justification="test"))
        assert call("act_CorrectPrice", key="1", price=-1, reason="test")["isError"]
        # Hold the write until admission closes. The accepted edit must finish exactly once.
        with ThreadPoolExecutor() as pool, closing(sqlite3.connect(project / ".onto/edits.sqlite")) as db:
            db.execute("BEGIN IMMEDIATE")
            edit = pool.submit(call, "act_CorrectPrice", key="1", price=125000, reason="test")
            time.sleep(0.1)  # Give the blocked edit the single slot before probing admission.
            assert not edit.done(), edit.result()
            end = time.monotonic() + 3
            while request("ping", session=sid, status=None) != 429:
                assert time.monotonic() < end
                time.sleep(0.025)
            proc.terminate()
            while request("ping", session=sid, status=None) != 503:
                assert time.monotonic() < end
            db.rollback()
            assert not edit.result()["isError"]
            proc.wait(timeout=5)
    assert len(json.loads(cli("history", "Listing", "1"))) == 1
    assert json.loads(cli("get", "listing-maintenance", "Listing", "1"))["price"] == 125000
    with serve(binary, project, "agent-outreach") as (url, token, _, _):
        sid = request()
        assert "+40700000001" not in str(call("get", object="Agent", key="100"))
        assert "+40700000001" in str(call("get", object="Agent", key="100", justification="contact"))
        assert "contact" in cli("audit")
    print("Local starter, HTTP security, limits and edits passed")


def author(binary, project):
    path = project / "ontology.yaml"
    original = (ROOT / "examples/listings/ontology.yaml").read_bytes()
    path.write_bytes(original)
    with serve(binary, project, author=True, DATABASE_URL="unreachable") as (url, token, _, _):
        def post(data, status=200, route="/author", **headers):
            conn = http.client.HTTPConnection(urlsplit(url).netloc, timeout=10)
            body = data if isinstance(data, str) else json.dumps(data)
            conn.request("POST", route, body, {"Content-Type": "application/json",
                         "Authorization": "Bearer " + token, **headers})
            response = conn.getresponse()
            raw = response.read()
            conn.close()
            assert response.status == status, (response.status, raw[:180])
            assert response.getheader("Cache-Control") == "no-store"
            if status == 200:
                return json.loads(raw)
            assert not raw

        start = {"operation": "open"}
        post(start, 401, Authorization="Bearer invalid")
        post(start, 403, Host="invalid.test")
        post(start, 403, Origin="https://invalid.test")
        post(start, 404, "/mcp")
        post('{"operation":"open","operation":"open"}', 400)
        draft = post(start)
        model = draft["model"]
        export = {"operation": "export", "model": model}
        check = {"operation": "validate", "model": model}
        assert post(export)["yaml"].encode() == original
        for obj, key in [(model["actions"]["CorrectPrice"], "rules"), (model["objects"]["StreetStats"], "sql")]:
            saved = obj[key]
            obj[key] = [] if key == "rules" else "SELECT 1"
            assert "error" in post(check) and "error" in post(export)
            obj[key] = saved
        model["objects"]["Visit"] = {
            "source": "data/visits.csv", "properties": {"visit_id": {}, "listing_id": {},
            "contact": {"tags": ["identifier"]}}, "key": "missing",
            "links": {"listing": {"via": "listing_id", "to": "Listing"}}}
        assert "error" in post(check) and "error" in post(export)
        model["objects"]["Visit"]["key"] = "visit_id"
        model["purposes"]["listing-maintenance"]["reads"] += ["Visit.visit_id", "Visit.listing_id"]
        review = post(check)
        assert review["impact"]["objects"] == ["Visit"]
        assert "listing-maintenance" in review["impact"]["purposes"] and review["impact"]["expand"] > 0
        assert "Visit.listing → Listing" in review["impact"]["links"]
        model["objects"]["Listing"]["source"] = "data/revised.csv"
        impact = post(check)["impact"]
        assert "StreetStats" in impact["derived"] and "CorrectPrice" in impact["actions"]
        model["objects"]["Listing"]["source"] = "data/listings/"
        def decisions(p):
            return {(r["kind"], r["name"]): r["decision"] for r in review["access"][p] if r["object"] == "Visit"}
        assert decisions("owner")["field", "contact"] == "requires_justification"
        assert decisions("listing-maintenance")["field", "contact"] == "denied"
        assert decisions("listing-maintenance")["incoming", "listing"]
        assert not decisions("agent-outreach")["forward", "listing"]
        assert post(export)["yaml"] == review["yaml"] == post(export)["yaml"]
        proposal = post(dict(operation="proposal", model=model, note="Review Visit"))
        def inspect(file):
            return post(dict(operation="inspect_proposal", document=json.dumps(file)))
        assert inspect(proposal)["review"] == review
        assert "error" in inspect(proposal | dict(base="stale"))
        assert "error" in inspect(proposal | dict(review={"expand":0}))
        assert "error" in inspect(proposal | dict(model=model | dict(actions={})))
        assert "error" in post(dict(operation="inspect_proposal", document='{"base":"one","base":"two"}'))
        assert post(start)["yaml"].encode() == original
        assert path.read_bytes() == original and list(project.iterdir()) == [path]
        path.write_bytes(original + b"\n")
        assert "error" in inspect(proposal)
        assert "error" in post(export)
        path.unlink()
        assert "error" in post(export)
    sql = project / "total.sql"
    sql.write_text("SELECT 1 AS id")
    path.write_text("""objects:
  Total: {sql_file: total.sql, key: id, properties: {id: {}}}
purposes:
  local: {reads: []}
""")
    with serve(binary, project, author=True) as (url, token, _, _):
        model = post(start)["model"]
        model["purposes"]["local"]["reads"] = ["Total.id"]
        file = post(dict(operation="proposal", model=model, note="Review grant"))
        assert inspect(file)["model"] == model
        sql.write_text("SELECT 2 AS id")
        assert "error" in inspect(file)
        assert "error" in post(dict(operation="export", model=model))
    sql.unlink()
    path.write_bytes(original.replace(b"key: listing_id", b"key: listing_id\n    key: listing_id"))
    assert subprocess.run([binary, "author"], cwd=project, env={"PATH": os.environ["PATH"]}, timeout=4).returncode == 2
    old_token = token
    for args in [[], ["--playground"]]:
        with tempfile.TemporaryDirectory() as folder:
            subprocess.run([binary, "init", *args], cwd=folder, env={"PATH": os.environ["PATH"]},
                           stdout=subprocess.DEVNULL, check=True)
            with serve(binary, Path(folder), author=True) as (url, token, _, _):
                post(start, 401, Authorization="Bearer " + old_token)
                initial = post(start)
                document = {"operation": "export", "model": initial["model"]}
                assert post(document)["yaml"].encode() == (Path(folder) / "ontology.yaml").read_bytes()
                initial["model"]["objects"]["Agent"]["properties"]["name"]["tags"] = ["001", "true", "<tag>"]
                assert "001" in post(document)["yaml"]
    print("Offline author access, validation and export passed")


def query_output(binary, project):
    import csv
    import io

    def run(*args, fail=False):
        p = subprocess.run([binary, *args], cwd=project, env={"PATH": os.environ["PATH"]},
                           capture_output=True, text=True, timeout=20)
        assert bool(p.returncode) == fail, p.stderr
        if fail:
            assert not p.stdout
        return p.stdout

    run("init")
    sql = "SELECT value AS id, 'a,b' AS label FROM generate_series(1, 20000) ORDER BY value"
    args = ["query", "local", sql]
    rows = list(csv.reader(io.StringIO(run(*args, "--format", "csv"))))
    assert rows == [["id", "label"]] + [[str(i), "a,b"] for i in range(1, 20001)]
    lines = run(*args, "--format", "ndjson").splitlines()
    assert [json.loads(line) for line in lines] == [{"id": i, "label": "a,b"} for i in range(1, 20001)]
    table = run(*args)
    assert table.count("| id") == 1 and "| 1     | a,b   |" in table and "| 20000 | a,b   |" in table
    bad = "SELECT CAST(CASE WHEN value = 20000 THEN 'bad' ELSE CAST(value AS VARCHAR) END AS INT) FROM generate_series(1,20000)"
    run("query", "local", bad, fail=True)
    assert run("query", "local", "SELECT 1 AS id WHERE false", "--format", "csv") == "id\n"
    run(*args, "--format", "unknown", fail=True)
    snap = run("snapshot", "create").strip()
    assert run("query", "local", "SELECT phone FROM agent", "--format", "ndjson", "--at", snap) == '{"phone":null}\n'
    config = project / "ontology.yaml"
    config.write_text(config.read_text().replace("Agent.name]", "Agent.name, Agent.phone]"))
    args = ["query", "local", "SELECT phone FROM agent", "review", "--format", "csv"]
    # Identifier output waits for its audit entry: a failed audit write shows nothing.
    with closing(sqlite3.connect(project / ".onto/edits.sqlite")) as db:
        db.execute("CREATE TRIGGER fail BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT, 'test'); END")
        db.commit()
        run(*args, fail=True)
        db.execute("DROP TRIGGER fail")
        db.commit()
    assert "private-555" in run(*args)
    assert "Agent.phone" in run("audit")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        query_output(Path(sys.argv[1]).resolve(), Path(tmp))
    with tempfile.TemporaryDirectory() as tmp:
        author(Path(sys.argv[1]).resolve(), Path(tmp))
    with tempfile.TemporaryDirectory() as tmp:
        project = Path(tmp) / "project with spaces"
        project.mkdir()
        exercise(Path(sys.argv[1]).resolve(), project)
        with tempfile.TemporaryDirectory() as folder:
            exercise(Path(sys.argv[1]).resolve(), Path(folder), playground=True)
        with tempfile.TemporaryDirectory() as folder:
            exercise(Path(sys.argv[1]).resolve(), Path(folder), temporal=True)
        with tempfile.TemporaryDirectory() as folder:
            exercise(Path(sys.argv[1]).resolve(), Path(folder), reconcile=True)
