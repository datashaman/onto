"""Compare CLI peak RSS and elapsed time on CSV scans and repeated SQLite edits."""
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

binary = Path(sys.argv[1]).resolve()
size = int(sys.argv[2]) if len(sys.argv) > 2 else 100_000
env = {k: os.environ[k] for k in ("PATH", "HOME", "USER") if k in os.environ}


def measure(label, expected, *args):
    with tempfile.TemporaryFile() as out:
        start = time.monotonic()
        with subprocess.Popen([binary, *args], cwd=root, env=env, stdout=out) as process:
            _, status, usage = os.wait4(process.pid, 0)
            process.returncode = os.waitstatus_to_exitcode(status)
        elapsed = time.monotonic() - start
        out.seek(0)
        result = out.read().decode()
        assert process.returncode == 0 and expected in result, result
        mib = usage.ru_maxrss / (1024**2 if sys.platform == "darwin" else 1024)
        print(f"{label:25} {elapsed:.3f}s {mib:.1f} MiB")


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    subprocess.run([binary, "init"], cwd=root, env=env, check=True, stdout=subprocess.DEVNULL)
    source = root / "data/Listing.csv"
    original = source.read_text()
    with source.open("w") as csv:
        csv.write(original.splitlines()[0] + "\n")
        for i in range(size):
            csv.write(f"{i},120000,7\n")
    measure(f"{size} CSV rows", str(size), "query", "local", "select count(price) from listing")
    (root / "profile").mkdir()
    (root / "profile/Listing.csv").write_bytes(source.read_bytes())
    source.write_text(original)
    query = ("query", "local", "select price from listing where listing_id='1'")
    measure("no edits", "120000", *query)
    with sqlite3.connect(root / ".onto/edits.sqlite") as db:
        db.executemany("""INSERT INTO edits(actor,purpose,reason,action,object,key,before,after)
            VALUES ('bench','local','bench','update','Listing','1','{}',?)""",
            (('{"price":"%d"}' % i,) for i in range(1, size + 1)))
    measure(f"{size} edits, one field", str(size), *query)
    root = root / "profile"
    measure(f"{size} discovery rows", f"{size} rows", "init", ".")
