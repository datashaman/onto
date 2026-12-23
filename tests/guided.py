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


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        sheets(binary)
    print("Guided onboarding passed")
