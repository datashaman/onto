import base64
import hashlib
import io
import zipfile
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
    engine = payload.pop("packageRoot", engine)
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
        self.entry["env"]["ONTO_MAX_RESULT_ROWS"] = "1"
        self.save()
        with self.assertRaises(projects.Refused):
            self.query("SELECT code FROM Products LIMIT 2")
        engines.REGISTRY.unlink()
        with self.assertRaises(projects.Refused):
            self.query(sql)

    def test_identity(self):
        self.entry["grants"]["alice"].update(match=True)
        self.save()
        (self.folder/"ontology.yaml").write_text("""
objects:
  LeftSource: {source: left.csv, key: id, properties: {id: {}, name: {}}}
  RightSource: {source: right.csv, key: id, properties: {id: {}, name: {}}}
reconciliation:
  Customer:
    sources: [LeftSource, RightSource]
    match: [{fields: [name], normalize: [trim]}]
    fields: [name]
    reviewers: [analyst]
purposes:
  analyst: {reads: [LeftSource.*, RightSource.*, Customer.*]}
actions: {}
""")
        (self.folder/"left.csv").write_text("id,name\nC1,Jane\n")
        (self.folder/"right.csv").write_text("id,name\nB1,Jane\n")
        scan = json.loads(self.call("scanMatches",view="Customer")["review"])
        args = dict(view="Customer",decision=dict(revision=scan["revision"],reason="Checked",
                    action=dict(kind="confirm",anchor="C1",members={"RightSource":"B1"})))
        token = self.call("previewMatch",**args)["token"]
        self.call("cancelMatch",token=token,**args)
        with self.assertRaises(projects.Refused):
            self.call("confirmMatch",token=token,**args)
        token = self.call("previewMatch",**args)["token"]
        result = self.call("confirmMatch",token=token,**args)
        self.assertTrue(json.loads(result["review"])["recorded"])
        with self.assertRaises(projects.Refused):
            self.call("previewMatch",**args)

    def test_package(self):
        self.enterContext(patch.object(engines,"PACKAGES",projects.ROOT/"packages"))
        def pin(extra):
            raw = io.BytesIO()
            with zipfile.ZipFile(raw,"w") as z:
                for name in ("ontology.yaml","products.csv","orders.json"):
                    z.write(self.folder/name,name)
                z.writestr(extra,"SELECT * FROM Orders")
            self.entry["package_sha256"] = hashlib.sha256(raw.getvalue()).hexdigest()
            self.save()
            return base64.b64encode(raw.getvalue()).decode()
        archive = pin("queries/orders.sql")
        self.assertFalse(self.call("list")["projects"][0]["installed"])
        with self.assertRaises(projects.Refused):
            self.call("installPackage",archive=archive)
        self.entry["grants"]["alice"].update(install=True,operate=True)
        self.save()
        with self.assertRaises(projects.Refused):
            self.call("installPackage",archive="YQ==")
        self.call("installPackage",archive=archive)
        self.assertTrue(self.call("list")["projects"][0]["installed"])
        model = self.folder/"ontology.yaml"
        model.rename(self.folder/"old.yaml")
        self.assertIn("report",self.call("refresh"))
        (self.folder/"old.yaml").rename(model)
        for bad in ("../escape",".onto/store","output/file","/absolute"):
            with self.assertRaises(projects.Refused):
                self.call("installPackage",archive=pin(bad))
        with self.assertRaises(projects.Refused):
            self.call("plan")

    def test_controls(self):
        for op in engines.CONTROLS:
            with self.assertRaises(projects.Refused):
                self.call(op)
        self.entry["grants"]["alice"].update(compare=True,discover=True,monitor=True,baseline=True,
                                               inspect=True,tenant="fixed",match=True)
        self.entry["dataset"] = "only"
        self.save()
        self.assertIn("report",self.call("compare",left="analyst",right="analyst"))
        self.assertIn("report",self.call("discover"))
        self.assertIn("report",self.call("quality"))
        self.call("saveSchema",baseline="initial")
        self.assertIn("report",self.call("drift",baseline="initial"))
        for value in ("initial","../escape","--help"):
            with self.assertRaises(projects.Refused):
                self.call("saveSchema",baseline=value)
        with patch.object(projects,"worker",return_value={}) as worker:
            self.call("tenantReport",tenant="other",dataset="other")
            payload = worker.call_args.args[0]
            self.assertEqual(payload["params"],["only","fixed"])
            self.assertNotIn("API_TOKEN",payload["env"])
            args = dict(view="Customer",decision={"reason":"test"})
            token = self.call("previewMatch",**args)["token"]
            with self.assertRaises(projects.Refused):
                self.call("confirmMatch",token=token,view="Customer",decision={})
            self.call("confirmMatch",token=token,**args)
            with self.assertRaises(projects.Refused):
                self.call("confirmMatch",token=token,**args)

    def test_maintenance(self):
        self.call("read",tool="describe",args={})
        for op in ("doctor","audit","verifyProjection","rebuildProjection"):
            with self.assertRaises(projects.Refused):
                self.call(op)
        self.entry["grants"]["alice"].update(diagnose=True,audit=True,recover=True)
        self.save()
        self.assertNotIn("private-value",str(self.call("doctor")))
        self.assertIn("report",self.call("audit"))
        with self.assertRaises(projects.Refused):
            self.call("rebuildProjection",confirm="wrong")
        self.assertIn("verified",self.call("rebuildProjection",confirm="engine-sales")["report"])
        self.assertIn("verified",self.call("verifyProjection")["report"])
        self.assertEqual(self.call("activity")["events"][0]["operation"],"verifyProjection")
        self.assertFalse(self.call("activity","bob")["events"])

    def test_jobs_and_edits(self):
        args = dict(tool="act_Adjust", args=dict(key="1", reason="test", amount=25))
        for op in ["test", "plan", "refresh", "schedule", "correct"]:
            with self.assertRaises(projects.Refused):
                self.call(op, **args)
        self.entry["grants"]["alice"].update(correct=True, operate=True)
        self.save()
        with self.assertRaises(projects.Refused):
            self.call("correct", tool="act_Adjust", args=dict(key="1", reason="test", amount=-2))
        self.call("correct", **args)
        with self.assertRaises(projects.Refused):
            self.call("history",object="Orders",key="1")
        self.entry["grants"]["alice"]["history"] = True
        self.save()
        with self.assertRaises(projects.Refused):
            self.call("history",object="Orders",key="--help")
        self.assertIn("25",self.call("history",object="Orders",key="1")["report"])
        self.assertEqual(self.query("SELECT amount FROM Report"), [dict(amount=25)])
        (self.folder / "onto.tests.yaml").write_text("cases: [{purpose: analyst, read: Orders.private, expect: denied}]")
        self.assertIn("Report", self.call("plan")["report"])
        self.assertIn("pass", self.call("test")["report"])
        self.assertIn("built", self.call("refresh")["report"])
        output = self.folder / "output/report.parquet"
        self.assertTrue(output.is_file())
        self.call("schedule", hours=24)
        self.assertEqual(self.call("list")["projects"][0]["hours"], 24)
        import refresh
        import sqlite3
        path = projects.ROOT / (engines.workspaces.identity("issuer", "alice")+".sqlite")
        with projects.closing(sqlite3.connect(path)) as db, db:
            db.execute("update schedules set due='2000-01-01'")
        refresh.refresh_owner("issuer", "alice", path)
        item = self.call("list")["projects"][0]
        self.assertEqual(item["status"], "Succeeded")
        self.assertEqual([e["trigger"] for e in item["history"]], ["Scheduled","Manual"])
        self.assertNotIn("private-value", str(item))
        self.call("schedule", hours=0)
        (self.folder / "onto.metrics.yaml").write_text("bad: {purpose: analyst, assert: SELECT false}")
        with self.assertRaises(projects.Refused):
            self.call("test")
