"""Exercise guided init on a pseudo-terminal, with no desktop or live credentials."""
from contextlib import contextmanager
from copy import deepcopy
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from xml.etree import ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[1]


@contextmanager
def terminal(binary, args, answers, command="init", **settings):
    master, slave = pty.openpty()
    env = {"PATH": os.environ["PATH"], **settings}
    proc = subprocess.Popen([binary, command, *args], stdin=slave, stdout=slave, stderr=slave, env=env)
    os.close(slave)
    try:
        os.write(master, answers.encode())
        output = b""
        while b"listening on" not in output:
            assert select.select([master], [], [], 20)[0], output
            try:
                chunk = os.read(master, 4096)
            except OSError:
                break
            if not chunk:
                break
            output += chunk
        yield proc, output.decode()
    finally:
        if proc.poll() is None:
            proc.terminate()
        # Drain server logs so a full PTY cannot block shutdown.
        while select.select([master], [], [], 0.1)[0]:
            try:
                if not os.read(master, 4096):
                    break
            except OSError:
                break
        os.close(master)
        proc.wait(timeout=10)


def guided(binary, args, answers, fail=False, **settings):
    with terminal(binary, ["--guided", *args], answers, **settings) as (proc, output):
        assert (proc.wait(timeout=5) != 0) == fail, output
        return output


def database(binary, args, table, **settings):
    with tempfile.TemporaryDirectory() as tmp:
        if args[0].startswith("sqlite:"):
            shutil.copy("business.db", tmp)
        output = guided(binary, args, f"{table}\nn\n1\nn\ny\nn\n", ONTO_DIR=tmp, **settings)
        yaml = (Path(tmp) / "ontology.yaml").read_text()
        assert "orders:" in yaml and "customers:" not in yaml and "links:" not in yaml, output
        assert "expected allowed" in output and "expected denied" in output


def preview(binary):
    args = ["--guided", "./operations.xlsx"]
    with terminal(binary, args, "2\nn\n\n4\nn\nmanual\n") as (proc, output):
        assert "39 rows" in output and "Choice [1]" in output, output
        url = re.search(r"Explorer  (http://\S+/)", output)[1]
        path = Path(re.search(r"cat '([^']+)'", output)[1])
        token = path.read_text()
        headers = {"Authorization": "Bearer " + token}
        for route, auth, code in [("preview", {}, 401), ("mcp", headers, 404), ("author", headers, 404),
                                  ("preview", headers | {"Origin": "http://example.org"}, 403)]:
            try:
                urlopen(Request(url + route, headers=auth), timeout=5)
                raise AssertionError(route)
            except HTTPError as e:
                assert e.code == code, e
        with urlopen(Request(url + "preview", headers=headers), timeout=5) as response:
            data = json.load(response)
        assert list(data) == ["orders"]
        assert data["orders"]["values"] == {"id": ["001", "002"] + ["001"] * 37}
        assert list(data["orders"]["fields"]) == ["id"]
        if "--browser" in sys.argv:
            subprocess.run(["node", ROOT / "tests/explorer.cjs", "preview", url],
                           input=token, text=True, check=True, timeout=60)
        proc.send_signal(signal.SIGINT)
        assert proc.wait(timeout=10) == 0 and not path.exists()


def sheets(binary):
    args = ["./operations.xlsx"]
    config = Path("ontology.yaml")
    tests = Path("onto.tests.yaml")
    source = ROOT / "tests/operations.xlsx"
    Path(args[0]).write_bytes(source.read_bytes())
    run = subprocess.run([binary, "init", "--guided", *args], capture_output=True, timeout=5)
    assert run.returncode and b"terminal" in run.stderr
    url = "https://docs.google.com/spreadsheets/d/example/edit?gid=0"
    conflict = guided(binary, [url], "q\n", fail=True, SHEETS_SPREADSHEET_ID="different")
    assert "fresh alias" in conflict and "example" not in conflict
    override = guided(binary, [url], "\n", fail=True, SHEETS_ACCESS_TOKEN="")
    assert "overrides saved" in override and "example" not in override
    guided(binary, args, "0\n2\nn\nq\n", fail=True)
    guided(binary, args, "\x04", fail=True)
    config.symlink_to("missing")
    guided(binary, args, "1\nn\n2\ny\n1\nn\ny\n", fail=True)
    assert config.is_symlink() and not tests.exists()
    config.unlink()
    with tempfile.TemporaryDirectory() as folder:
        shutil.copy(args[0], folder)
        with terminal(binary, ["--guided", *args], "1\nn\n2\ny\n1,2\nn\ny\nmanual\n",
                      ONTO_DIR=folder) as (proc, output):
            assert "expected requires_justification" in output and "listening on" in output, output
            proc.send_signal(signal.SIGINT)
            assert proc.wait(timeout=10) == 0
        subprocess.run([binary, "test"], cwd=folder, check=True)
    assert not config.exists()
    answers = "2\nn\n2\ny\n1,4\nn\ny\nn\n"
    tests.write_text("keep")
    guided(binary, args, answers, fail=True)
    assert not config.exists() and tests.read_text() == "keep"
    tests.unlink()
    guided(binary, args, answers)
    assert 'reads: ["orders.amount","orders.id"]' in config.read_text()
    assert tests.read_text().count("expect: denied") == 4
    subprocess.run([binary, "test"], check=True)
    config.unlink()
    tests.unlink()
    Path(".gitignore").unlink()
    with zipfile.ZipFile(source) as src, zipfile.ZipFile(args[0], "w") as dst:
        for entry in src.namelist():
            content = src.read(entry)
            if entry == "xl/worksheets/sheet1.xml":
                root = ET.fromstring(content)
                rows = root.find("{*}sheetData")
                for i in range(4, 41):
                    row = deepcopy(rows[1])
                    row.set("r", str(i))
                    for cell in row:
                        cell.set("r", cell.get("r")[0] + str(i))
                    rows.append(row)
                content = ET.tostring(root)
            dst.writestr(entry, content)
    limit = guided(binary, args, "2\nn\n\n4\nn\n", fail=True, ONTO_MAX_RESULT_ROWS="10")
    assert "ONTO_MAX_RESULT_ROWS" in limit
    preview(binary)
    assert os.listdir() == ["operations.xlsx"]


def help_checks(binary):
    env = {"PATH": os.environ["PATH"], "ONTO_DIR": "missing", "DATABASE_URL": "invalid"}

    def help_text(*args):
        run = subprocess.run([binary, *args], env=env, capture_output=True, text=True, timeout=5, check=True)
        assert not run.stderr
        return run.stdout

    version = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
    assert help_text("--version") == f"onto {version}\n"
    overview = help_text()
    assert overview == help_text("-h") == help_text("--help")
    reference = (ROOT / "docs/reference.md").read_text().split("## CLI reference\n", 1)[1].split("\n## ", 1)[0]
    commands = set(re.findall(r"^#### onto (\w+)$", reference, re.M))
    assert commands == set(re.findall(r"^- `onto (\w+)", reference, re.M))
    assert commands == set(re.findall(r"^  (\w+) +", overview, re.M))
    for command in commands:
        body = help_text(command, "-h")
        assert body == help_text(command, "--help") and "Example" in body and "onto " + command in body
        if command == "history":
            assert "<dataset>" in body and "onto history <Object>" in body
    bad = subprocess.run([binary, "unknown-secret", "--help"], env=env, capture_output=True, timeout=5)
    assert bad.returncode and b"onto --help" in bad.stderr and b"secret" not in bad.stderr and not bad.stdout
    assert not os.listdir()


def partial_discovery(binary):
    def init(*args, ok=True):
        result = subprocess.run([binary, "init", *args], env={"PATH": os.environ["PATH"]},
                                text=True, capture_output=True, timeout=15)
        assert (result.returncode == 0) == ok, result
        return result.stdout + result.stderr

    data = Path("data")
    data.mkdir()
    (data / "Orders.csv").write_text("id,amount\n1,10\n2,20\n")
    (data / "Client.csv").write_text("code,label\n1,Anna\n2,Bob\n")
    message = init("./data")
    assert "Client=code" in message and "--draft" in message
    assert "Client.csv" not in Path("ontology.yaml").read_text()
    assert "--draft" in init("./data", "Client=code", ok=False)
    before = {p: p.read_bytes() for p in Path(".").iterdir() if p.is_file()}
    args = ["--draft", "retry", "./data", "Client=code"]
    init(*args)
    draft = Path("ontology.retry.yaml").read_text()
    assert "Client.csv" in draft and "Orders.csv" in draft and "key: code" in draft and "reads: []" in draft
    assert "Client.code" in Path("onto.tests.retry.yaml").read_text()
    init(*args, ok=False)
    assert Path("ontology.retry.yaml").read_text() == draft
    init("--draft", "../bad", "./data", ok=False)
    Path("onto.tests.other.yaml").symlink_to("ontology.yaml")
    init("--draft", "other", "./data", "Client=code", ok=False)
    assert not Path("ontology.other.yaml").exists()
    assert all(p.read_bytes() == content for p, content in before.items())


def local_files(binary):
    env = {"PATH": os.environ["PATH"]}
    data = Path("data")
    data.mkdir()
    customer = data / "Customer.csv"
    customer.write_text("id,name,phone\n001,Ana,5550101\n002,Ion,5550102\n--help,Test,5550103\n")
    (data / "Broken.csv").write_text('id,name\n1,"unclosed\n')
    (data / "Missing.csv").write_text("id\n1\n1\n")
    (data / "Customer.json").write_text('{"id":1}\n')
    original = {p: p.read_bytes() for p in data.iterdir()}
    args = ["./data"]
    run = subprocess.run([binary, "init", "--guided", *args], capture_output=True, env=env, timeout=5)
    assert run.returncode and b"onto init ./data" in run.stderr
    assert "without key overrides" in guided(binary, [*args, "Customer=id"], "", fail=True)
    assert "same object name" in guided(binary, args, "2,3\nn\nq\n", fail=True)
    assert "stable" in guided(binary, args, "4\nn\nq\n", fail=True)
    guided(binary, args, "\x04", fail=True)
    plan = "2\nn\n1\ny\n1,2\nn\n"
    output = guided(binary, args, plan + "n\n")
    assert "Cannot inspect" not in output and "5550101" not in output and "Deny Customer.phone" in output
    assert os.listdir() == ["data"]
    tests = Path("onto.tests.yaml")
    tests.symlink_to(customer)
    guided(binary, args, plan + "y\n", fail=True)
    assert tests.is_symlink() and not Path("ontology.yaml").exists()
    tests.unlink()
    with terminal(binary, ["--guided", *args], "1\nn\n" + plan + "y\nmanual\n") as (proc, output):
        assert "listening on" in output, output
        token_path = Path(re.search(r"cat '([^']+)'", output)[1])
        old_token = token_path.read_text()
        proc.send_signal(signal.SIGINT)
        assert proc.wait(timeout=10) == 0 and not token_path.exists()
    from local import serve
    with serve(binary, Path.cwd(), "local") as (url, token, _, _):
        assert old_token != token
        if "--browser" in sys.argv:
            subprocess.run(["node", ROOT / "tests/explorer.cjs", "files", url],
                           input=token, text=True, check=True, timeout=60)
    assert "Cannot inspect Broken.csv" in output and "onto serve --local local" in output
    assert tests.read_text().count("expect: allowed") == 2 and tests.read_text().count("expect: denied") == 1
    subprocess.run([binary, "test"], env=env, check=True)
    for key, name in [("001", "Ana"), ("--help", "Test")]:
        row = subprocess.check_output([binary, "get", "local", "Customer", key], env=env)
        assert json.loads(row) == {"id": key, "name": name}
    assert b"denied" in subprocess.check_output([binary, "explain", "local", "Customer.phone"], env=env)
    assert all(p.read_bytes() == contents for p, contents in original.items())
    with tempfile.TemporaryDirectory() as dest:
        folder = Path(dest) / "data"
        folder.mkdir()
        shutil.copy(ROOT / "tests/customers.parquet", folder)
        (folder / "parts").mkdir()
        (folder / "parts/part.json").write_text('{"id":1}\n')
        (folder / "orders.json").write_text('{"id":2}\n')
        out = guided(binary, args, "1,2,3\nn\n" + "1\ny\n"*3 + "\n\n\nn\ny\nn\n", ONTO_DIR=dest)
        assert "onto author" in out and "onto test" in out
        yaml = (Path(dest) / "ontology.yaml").read_text()
        assert "reads: []" in yaml and all(name in yaml for name in ["customers.parquet", "parts/", "orders.json"])


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    for check in (help_checks, partial_discovery, local_files, sheets):
        with tempfile.TemporaryDirectory() as tmp:
            os.chdir(tmp)
            check(binary)
    print("Guided onboarding passed")
