import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import engines
import projects


def local(payload, *, engine, network):
    assert not network
    script = "import project_worker,json,sys; print(json.dumps(project_worker.live(json.load(sys.stdin))))"
    result = subprocess.run([sys.executable, "-B", "-c", script], cwd=engine, timeout=45,
                            env=dict(os.environ, PYTHONPATH=str(Path(__file__).resolve().parent)),
                            input=json.dumps(payload), text=True, capture_output=True, check=True)
    reply = json.loads(result.stdout)
    if "error" in reply:
        raise projects.Refused(reply["error"])
    return reply


class Engines(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(projects, "ROOT", root))
        self.enterContext(patch.object(engines, "ROOT", root))
        self.enterContext(patch.object(engines, "REGISTRY", root / "engines.json"))
        self.entry = dict(issuer="issuer", env={"API_TOKEN":"private-value"},
                          grants={"alice":dict(purpose="analyst")})
        self.save()
        self.folder = root / "sales"
        self.folder.mkdir(mode=0o755)
        self.folder.chmod(0o755)
        for name in [".onto", "output"]:
            folder = self.folder / name
            folder.mkdir()
            if os.getenv("TEST_PROJECT_DOCKER"):
                os.chown(folder,65534,65534)
        if not os.getenv("TEST_PROJECT_DOCKER"):
            self.enterContext(patch.object(projects, "worker", local))
        (self.folder / "ontology.yaml").write_text("""
objects:
  Orders:
    source: orders.json
    key: id
    properties: {id: {}, amount: {}, private: {}}
  Products:
    source: products.csv
    key: code
    properties: {code: {}, name: {}}
  Report:
    sql: SELECT id, amount FROM Orders
    key: id
    properties: {id: {}, amount: {}}
    materialize: {target: output/report.parquet}
purposes:
  analyst:
    reads: [Orders.id, Orders.amount, Products.*, Report.*]
actions:
  Adjust:
    on: Orders
    set: [amount]
    rules: ["amount > 0"]
    purposes: [analyst]
""")
        (self.folder / "orders.json").write_text('{"id":1,"amount":12,"private":"hidden"}\n')
        (self.folder / "products.csv").write_text("code,name\n1,Apple\n")

    def save(self):
        engines.REGISTRY.write_text(json.dumps(dict(sales=self.entry)))
        engines.REGISTRY.chmod(0o600)

    def call(self, op="read", who="alice", **kwargs):
        return projects.projects("issuer", who, dict(operation=op,id="engine-sales",**kwargs) if op!="list" else dict(operation=op))

    def query(self, sql):
        reply = self.call(tool="query",args=dict(sql=sql,format="json"),purpose="owner",env={},network=True)
        return json.loads(reply["result"]["content"][0]["text"])

    def test_sources(self):
        self.assertNotIn("private-value", str(self.call("list")))
        self.assertEqual(self.call("list","bob")["projects"], [])
        with self.assertRaises(projects.Refused):
            self.call("read","bob",tool="describe",args={})
        with self.assertRaises(projects.Refused):
            self.call(tool="act_Adjust",args={})
        sql = "SELECT name,amount FROM Products JOIN Report ON CAST(code AS BIGINT)=id WHERE id=1"
        self.assertEqual(self.query(sql), [dict(name="Apple",amount=12)])
        self.assertNotIn("hidden", str(self.query("SELECT * FROM Orders")))
        with (self.folder / "products.csv").open("a") as f:
            for i in range(2,10002):
                f.write(f"{i}," + "a"*900 + "\n")
        self.assertGreater((self.folder / "products.csv").stat().st_size, projects.LIMIT)
        self.assertEqual(self.query("SELECT count(*) AS n FROM Products"), [dict(n=10001)])
        engines.REGISTRY.unlink()
        with self.assertRaises(projects.Refused):
            self.query(sql)
