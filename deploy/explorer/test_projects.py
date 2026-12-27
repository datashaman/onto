import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import projects

ROOT = Path(__file__).resolve().parents[2]


def create(name, raw, keys=None):
    return dict(operation="create", name="Inventory", files={name: base64.b64encode(raw).decode()}, keys=keys or [])


def local_worker(payload):
    result = subprocess.run([sys.executable, str(ROOT / "deploy/explorer/project_worker.py")],
                            input=json.dumps(payload), text=True, capture_output=True, check=True, timeout=30)
    reply = json.loads(result.stdout)
    if "error" in reply:
        raise projects.Refused(reply["error"])
    return reply


class Projects(unittest.TestCase):
    def setUp(self):
        folder = self.enterContext(tempfile.TemporaryDirectory())
        self.enterContext(patch.object(projects, "ROOT", Path(folder)))
        if not os.getenv("TEST_PROJECT_DOCKER"):
            self.enterContext(patch.object(projects, "worker", local_worker))

    def test_native_zip(self):
        import io
        import zipfile
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        def package(source="orders.csv", extra="queries/report.sql"):
            data = io.BytesIO()
            with zipfile.ZipFile(data,"w") as z:
                z.writestr("ontology.yaml",f"""
objects:
  Orders:
    source: {source}
    key: id
    properties: {{id: {{}}, amount: {{}}}}
  Report:
    sql: SELECT id, amount FROM Orders
    key: id
    properties: {{id: {{}}, amount: {{}}}}
    materialize: {{target: output/report.parquet}}
purposes:
  analyst: {{reads: [Report.*]}}
actions: {{}}
""")
                z.writestr("orders.csv","id,amount\n1,42\n")
                z.writestr(extra,"SELECT * FROM Orders")
            return base64.b64encode(data.getvalue()).decode()
        def create_zip(archive,**kw):
            return call("create",name="Sales",native=archive,purpose="analyst",**kw)["id"]
        for bad in ("../escape",".onto/store","output/file","/absolute","connections/x"):
            with self.assertRaises(projects.Refused):
                create_zip(package(extra=bad))
        key = create_zip(package(),env={"SECRET":"injected"},network=True,engine=True)
        self.assertTrue(call("list")["projects"][0]["native"])
        self.assertEqual(call("list","bob")["projects"],[])
        for op in ("audit","correct","tenantReport","rebuildProjection","publishPipeline"):
            with self.assertRaises(projects.Refused):
                call(op,id=key)
        self.assertIn("42",str(call("read",id=key,tool="query",args={"sql":"SELECT * FROM report"})))
        for op in ("plan","test","refresh"):
            self.assertIn("report",call(op,id=key))
        with self.assertRaises(projects.Refused):
            call("downloadBuild","bob",id=key)
        result = call("downloadBuild",id=key)
        with zipfile.ZipFile(io.BytesIO(base64.b64decode(result["data"]))) as z:
            self.assertTrue(z.read("output/report.parquet").startswith(b"PAR1"))
        entry = dict(target="s3://example/output.parquet",env={"TOKEN":"writer-only"})
        run = projects.worker
        def writer(payload,network=False):
            if not network:
                return run(payload)
            self.assertEqual(payload["writer"],entry["env"])
            self.assertNotIn("native",payload)
            self.assertNotIn("orders.csv",payload["ontology"])
            self.assertIn("SELECT * FROM published_input",payload["ontology"])
            return dict(published=True)
        revision = call("list")["projects"][0]["revision"]
        args = dict(id=key,key="id",destination="selected",revision=revision,pin=projects.connected.pin(entry))
        with self.assertRaises(projects.Refused):
            call("publishNative",**args)
        with patch.object(projects.connected,"writers",return_value={"selected":entry}), patch.object(projects,"worker",writer):
            for change in (dict(pin="wrong"),dict(revision="old")):
                with self.assertRaises(projects.Refused):
                    call("publishNative",**dict(args,**change))
            self.assertTrue(call("publishNative",**args)["published"])
        call("schedule",id=key,hours=1)
        call("delete",id=key)
        self.assertFalse(call("list")["projects"])
        offline = projects.worker
        def isolated(payload, **opts):
            self.assertFalse(opts)
            self.assertNotIn("private-url",str(payload))
            return offline(payload)
        with patch.object(projects.sources,"available") as entries:
            entries.return_value = {"sales":dict(object="Orders",key="id",url="private-url")}
            def route(payload, **opts):
                if opts.get("connector"):
                    self.assertNotIn("native",payload)
                    return dict(files={"Orders.json":base64.b64encode(b'{"id":2,"amount":77}').decode()})
                return isolated(payload,**opts)
            with patch.object(projects,"worker",route):
                key = create_zip(package("connections/sales/Orders.json"),aliases=["sales"])
                self.assertIn("77",str(call("read",id=key,tool="query",args={"sql":"SELECT * FROM report"})))
                entries.return_value = {}
                with self.assertRaises(projects.Refused):
                    call("refresh",id=key)

    def test_project_mcp(self):
        import admin
        import io
        key = projects.projects("issuer","alice",create("Orders.csv",b"id,amount\n1,42\n"))["id"]
        clients = projects.ROOT/"clients.json"
        self.enterContext(patch.object(projects,"CLIENTS",clients))
        grant = dict(issuer="issuer",subject="alice",project=key)
        clients.write_text(json.dumps(dict(agent=[grant])))
        clients.chmod(0o600)
        claims = dict(active=True,sub="alice",iss="issuer",client_id="agent",
                      aud="resource",scope="onto:use",exp=9999999999)
        self.enterContext(patch.dict(os.environ,ISSUER="https://issuer"))
        self.enterContext(patch.object(admin,"PRIVATE",projects.ROOT))
        for name in ("client_id","client_secret"):
            (projects.ROOT/name).write_text("test")
        self.enterContext(patch("admin.urlopen",side_effect=lambda *a,**kw:io.BytesIO(json.dumps(claims).encode())))
        def call(method, **params):
            return projects.project_mcp("token",dict(issuer="issuer",resource="resource"),
                dict(client="agent",id=key,rpc=dict(method=method,params=params)))
        self.assertIn("capabilities",call("initialize")["result"])
        self.assertEqual([t["name"] for t in call("tools/list")["result"]["tools"]],["describe","query","get"])
        self.assertIn("42",str(call("tools/call",name="get",arguments=dict(object="Orders",key="1"))))
        self.assertIn("error",call("tools/call",name="act_Adjust"))
        self.assertIn("error",call("tools/call",name="query",arguments=dict(sql="select 1",run_id="spoof")))
        for field,value in dict(client_id="other",sub="bob",scope="",aud="other").items():
            with patch.dict(claims,{field:value}), self.assertRaises(projects.Refused):
                call("tools/list")
        events = projects.projects("issuer","alice",dict(operation="activity",id=key))["events"]
        self.assertEqual(events[0]["operation"], "MCP agent · get")
        clients.unlink()
        with self.assertRaises(projects.Refused):
            call("tools/list")

    def test_native_round_trip(self):
        import io
        import zipfile
        def call(req):
            return projects.projects("issuer", "alice", req)
        req = create("Orders.csv", b"id,amount\n1,450\n", ["Orders=id"])
        key = call(req)["id"]
        self.assertEqual(call(dict(operation="list"))["projects"][0]["kind"], "snapshot")
        export = dict(operation="exportProject", id=key)
        with self.assertRaises(projects.Refused):
            projects.projects("issuer", "bob", export)
        with zipfile.ZipFile(io.BytesIO(base64.b64decode(call(export)["data"]))) as archive:
            self.assertEqual(set(archive.namelist()), {"ontology.yaml", "data/Orders.csv"})
            policy = archive.read("ontology.yaml").decode()
            self.assertEqual(archive.read("data/Orders.csv"), b"id,amount\n1,450\n")
        req.update(name="Copy", keys=[])
        for bad in (policy.replace("./data/", "../"), policy.replace("local:", "other:"), policy + "\nactions: {}\n", "objects: &a [*a]"):
            with self.assertRaises(projects.Refused):
                call(dict(req, ontology=bad))
        copy = call(dict(req, ontology=policy))["id"]
        self.assertIn("450", str(call(dict(operation="read", id=copy, tool="query",
                                           args=dict(sql="SELECT amount FROM Orders", format="json")))))

    def test_accounts_and_read_only_access(self):
        def call(req, who="alice"):
            return projects.projects("issuer", who, req)
        key = call(create("Orders.csv", b"id,amount\n1,450\n"))["id"]
        item, = call(dict(operation="list"))["projects"]
        self.assertEqual((item["id"], item["name"]), (key, "Inventory"))
        self.assertTrue(item["sourceAt"])
        self.assertEqual(call(dict(operation="list"), "bob")["projects"], [])
        query = dict(operation="read", id=key, tool="query", args=dict(sql="SELECT amount FROM Orders", format="json"))
        self.assertIn("450", call(query)["result"]["content"][0]["text"])
        delete = dict(operation="delete", id=key)
        for req in [query, delete]:
            with self.assertRaises(projects.Refused):
                call(req, "bob")
        with self.assertRaises(projects.Refused):
            call(dict(query, tool="act_Edit"))
        call(delete)
        with self.assertRaises(projects.Refused):
            call(query)

    def test_formats(self):
        for filename, raw, keys in [
            ("Items.json", b'[{"id":1,"name":"one"}]', []),
            ("customers.parquet", (ROOT / "tests/customers.parquet").read_bytes(), ["customers=name"]),
            ("Book.xlsx", (ROOT / "tests/operations.xlsx").read_bytes(), []),
        ]:
            with self.subTest(filename):
                self.assertIn("id", projects.projects("issuer", filename, create(filename, raw, keys)))

    def test_reject_before_processing(self):
        for req in [create("../out.csv", b"x"), create("x.yaml", b"x"),
                    create("x.csv", b"x", ["--guided"]), create("x.csv", b"x" * (projects.LIMIT + 1))]:
            with self.assertRaises(projects.Refused):
                projects.upload(req)

    @patch("workspaces.users.directory")
    def test_workspace_quality(self, directory):
        directory.return_value.return_value = [dict(id="bob", enabled=True)]
        def call(op, **args):
            return projects.projects("issuer","alice",dict(operation=op,**args))
        upload = create("Orders.csv", b"id,region,amount\n1,east,10\n2,west,-1\n3,west,-1\n4,north, \n")
        key = projects.projects("issuer","alice",upload)["id"]
        rules = [dict(field="Orders.amount",kind=k) for k in ("required","nonnegative","unique")]
        spec = dict(members=["bob"], purpose="sales", reads=["Orders.id","Orders.amount"],
                    column="region", value="east", quality=rules)
        args = dict(name="East",id=key,spec=spec)
        self.assertTrue(call("validateWorkspace",**args)["valid"])
        self.assertFalse(call("edit",id=key)["workspaces"])
        for region, rule in zip(("north","west","west"), rules):
            with self.assertRaisesRegex(projects.Refused,"Quality check failed"):
                call("validateWorkspace", **dict(args,spec=dict(spec,value=region,quality=[rule])))
        for bad in (dict(value="west"),dict(identifiers=["Orders.amount"]),
                    dict(quality=[dict(field="Orders.region",kind="required")]),dict(quality=rules*5)):
            with self.assertRaises(projects.Refused):
                call("publish",**dict(args,spec=dict(spec,**bad)))
        call("publish",**args)
        self.assertEqual(call("edit",id=key)["workspaces"][0]["spec"]["quality"],rules)

    @patch("workspaces.users.directory")
    def test_publish_and_revoke(self, directory):
        directory.return_value.return_value = [dict(id="bob", enabled=True)]
        def call(req, who="alice"):
            return projects.projects("issuer", who, req)
        upload = create("Orders.csv", b"id,region,amount,private,buyer_id\n1,east,450,secret,4\n2,west,900,hidden,5\n", ["Orders=id"])
        upload["files"].update(create("Buyers.csv", b"id,region,name\n4,east,May\n5,west,Lee\n")["files"])
        key = call(upload)["id"]
        spec = dict(members=["bob"], purpose="sales", column="region", value="east", reads=["Orders.id", "Orders.amount", "Orders.buyer_id", "Buyers.id", "Buyers.name"],
                    links=[dict(source="Orders", via="buyer_id", target="Buyers", label="buyer")])
        publish = dict(operation="publish", id=key, name="East", spec=spec)
        call(publish)
        item, = call(dict(operation="list"), "bob")["projects"]
        read = dict(operation="read", id=item["id"], tool="query", args=dict(sql="SELECT * FROM Orders", format="json"))
        result = call(read, "bob")["result"]["content"][0]["text"]
        self.assertIn("450", result)
        for value in ("900", "secret", "hidden"):
            self.assertNotIn(value, result)
        def get(value):
            return call(dict(read, tool="get", args=dict(object="Orders", key=value)), "bob")["result"]
        self.assertIn("May", get("1")["content"][0]["text"])
        self.assertTrue(get("2")["isError"])
        raw = call(dict(read, args=dict(sql="select * from onto_input_0", format="json")), "bob")
        self.assertEqual(json.loads(raw["result"]["content"][0]["text"]), [])
        with self.assertRaises(projects.Refused):
            call(dict(operation="edit", id=key), "bob")
        for operation in ("edit","delete","read"):
            with self.assertRaises(projects.Refused):
                call(dict(read, operation=operation), "eve")
        with self.assertRaises(projects.Refused):
            call(dict(publish, spec=dict(spec, column="missing")))
        space, = call(dict(operation="edit", id=key))["workspaces"]
        call(dict(operation="unpublish", id=key, workspace=space["id"], version=space["version"]))
        with self.assertRaises(projects.Refused):
            call(read, "bob")

    @patch("workspaces.users.directory")
    def test_workspace_metrics(self, directory):
        directory.return_value.return_value = [dict(id="bob", enabled=True)]
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        key = projects.projects("issuer", "alice", create("Sales.csv", b"id,day,total\n1,2026-01-01,5\n"))["id"]
        metric = dict(owner="Finance", unit="EUR", inclusion="Paid orders", rollup="sum", grain=["day"],
                      time=dict(kind="window", field="day", period="day", timezone="UTC"))
        spec = dict(members=["bob"], purpose="report", reads=["Sales.id","Sales.day","Sales.total"],
                    metrics={"Sales.total":metric})
        for bad in [dict(spec, reads=["Sales.id","Sales.total"]), dict(spec, identifiers=["Sales.day"]),
                    dict(spec, metrics={"Sales.total":dict(metric, grain=["total"])}),
                    dict(spec, metrics={"Sales.total":dict(metric, owner="")})]:
            with self.assertRaises((projects.Refused, subprocess.CalledProcessError)):
                call("publish", id=key, name="Revenue", spec=bad)
        call("publish", id=key, name="Revenue", spec=spec)
        self.assertEqual(call("edit", id=key)["workspaces"][0]["spec"]["metrics"], spec["metrics"])
        item, = call("list","bob")["projects"]
        reply = call("read", "bob", id=item["id"], tool="describe", args={})
        self.assertEqual(json.loads(reply["result"]["content"][0]["text"])["objects"]["Sales"]["metrics"]["total"], metric)

    @patch("users.directory")
    def test_reconciliation(self, directory):
        directory.return_value.return_value = [dict(id="bob", enabled=True)]
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        def orders(amount):
            return create("Orders.csv", f"id,region,amount\n1,east,{amount}\n2,west,20\n".encode())
        key = projects.projects("issuer", "alice", orders(5))["id"]
        output = call("create", name="Revenue", transform=dict(input=key, object="Totals", key="id",
                      sql="SELECT id, region, CAST(amount AS BIGINT) AS amount FROM Orders"))["id"]
        spec = dict(members=["bob"], purpose="report", column="region", value="east",
                    reads=["Totals.id","Totals.amount"])
        sql = "SELECT SUM(amount) AS actual, CAST(5 AS BIGINT) AS expected FROM Totals"
        def publish(query, **kw):
            call("publish", id=output, name="Revenue", spec=dict(spec, reconcile=query), **kw)
        for invalid in [sql.replace("5","25"), "SELECT amount FROM Totals", "SELECT region,region FROM Totals"]:
            with self.assertRaisesRegex(projects.Refused, "Reconciliation"):
                publish(invalid)
        self.assertEqual(call("list","bob")["projects"], [])
        publish(sql)
        space, = call("edit", id=output)["workspaces"]
        with self.assertRaises(projects.Refused):
            publish(sql.replace("5","6"), workspace=space["id"], version=space["version"])
        item, = call("list","bob")["projects"]
        self.assertTrue(item["verified"])
        self.assertNotIn("reconcile", item)
        path = projects.ROOT / (projects.workspaces.identity("issuer","alice") + ".sqlite")
        with projects.closing(projects.sqlite3.connect(path)) as db, db:
            db.execute("update projects set files=? where id=?", (json.dumps(orders(99)["files"]),key))
        with self.assertRaisesRegex(projects.Refused,"Reconciliation"):
            call("refresh", id=output)
        reply = call("read","bob",id=item["id"],tool="query",args=dict(sql="SELECT amount FROM Totals",format="json"))
        self.assertEqual(json.loads(reply["result"]["content"][0]["text"]), [dict(amount=5)])
        self.assertEqual(reply["warning"], "Refresh failed")
        self.assertEqual(next(p for p in call("list")["projects"] if p["id"]==output)["history"][0]["outcome"], "Reconciliation failed")
        call("unpublish", id=output, workspace=space["id"], version=space["version"])
        call("refresh", id=output)

    def test_dependency_retry(self):
        import refresh
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        source = projects.projects("issuer","alice",create("Orders.csv",b"id,amount\n1,10\n"))["id"]
        first = call("create", name="First",transform=dict(input=source,object="Sales",key="id",
            sql="SELECT id, CAST(amount AS BIGINT) AS amount FROM Orders"))["id"]
        last = call("create", name="Last",transform=dict(input=first,object="Totals",key="id",
            sql="SELECT id, amount FROM Sales"))["id"]
        path = projects.ROOT / (projects.workspaces.identity("issuer","alice")+".sqlite")
        def item(key):
            return next(p for p in call("list")["projects"] if p["id"]==key)
        def change(raw, sql):
            with projects.closing(projects.sqlite3.connect(path)) as db, db:
                db.execute("update projects set files=? where id=?", (json.dumps(create("Orders.csv",raw)["files"]),source))
                db.execute(sql)
            refresh.refresh_owner("issuer","alice",path)
        for key in (last,first):
            call("schedule",id=key,hours=1)
        with self.assertRaises(projects.Refused):
            call("monitor","bob",id=first,hours=2)
        call("monitor",id=first,hours=2)
        with projects.closing(projects.sqlite3.connect(path)) as db, db:
            db.execute("alter table refresh_history drop column elapsed_ms")
            db.execute("update snapshots set origin='2000-01-01' where project=?",(first,))
            db.execute("update projects set rowid=50 where id=?",(first,))
        self.assertTrue(item(first)["expired"])
        change(b"id,amount\n1,bad\n","update schedules set due='2000-01-01'")
        self.assertEqual(item(last)["history"][0]["outcome"],"Blocked by input")
        self.assertTrue(item(first)["retryAt"])
        self.assertIn("10",str(call("read",id=last,tool="get",args=dict(object="Totals",key="1"))))
        due = item(first)["due"]
        change(b"id,amount\n1,55\n","update monitors set retry_at='2000-01-01'")
        self.assertEqual(item(first)["due"],due)
        self.assertFalse(item(first)["expired"])
        for key in (first,last):
            event=item(key)["history"][0]
            self.assertEqual((event["trigger"],event["outcome"]),("Retry","Succeeded"))
            self.assertGreaterEqual(event["elapsedMs"],0)
            self.assertIsNone(item(key)["retryAt"])
        self.assertIn("55",str(call("read",id=last,tool="get",args=dict(object="Totals",key="1"))))
        change(b"id,amount\n1,bad\n","update schedules set due='2000-01-01'")
        change(b"id,amount\n1,bad\n","update monitors set retry_at='2000-01-01'")
        self.assertIsNone(item(first)["retryAt"])
        self.assertIsNone(item(last)["retryAt"])

    def test_connections(self):
        import sources
        registry = projects.ROOT / "sources.json"
        self.enterContext(patch.object(sources, "REGISTRY", registry))
        registry.write_text(json.dumps({"sales":dict(kind="postgres", subjects=["alice"], object="Orders",
                                                    key="id", url="private-url")}))
        registry.chmod(0o600)
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        self.assertEqual(call("list")["connections"], {"sales":"postgres"})
        self.assertEqual(call("list", "bob")["connections"], {})
        with self.assertRaises(projects.Refused):
            call("create", "bob", name="Copy", connection="sales")
        offline = projects.worker
        raw = b'{"id":1,"amount":100}'
        def run(payload, connector=False):
            if not connector:
                return offline(payload)
            self.assertEqual(payload["url"], "private-url")
            self.assertNotIn("subjects", payload)
            return dict(files={"Orders.json":base64.b64encode(raw).decode()})
        with patch.object(projects, "worker", run):
            key = call("create", name="Copy", connection="sales", url="browser")["id"]
            self.assertNotIn("private-url", str(call("list")))
            derived = call("create", name="Summary", transform=dict(input=key, object="Totals", key="id",
                           sql="SELECT id, amount FROM Orders"))["id"]
            def summary():
                return next(p for p in call("list")["projects"] if p["id"] == derived)
            raw = b'{"id":1,"amount":200}'
            call("refresh", id=key)
            self.assertEqual(summary()["warning"], "Newer input available")
            call("refresh", id=derived)
            self.assertIsNone(summary()["warning"])
            raw = b'{"id":1,"other":300}'
            with self.assertRaises(projects.Refused):
                call("refresh", id=key)
            self.assertEqual(summary()["warning"], "Upstream refresh failed")
            call("refresh", id=derived)
            self.assertEqual(summary()["history"][0]["outcome"], "Stale input")
            with patch("users.directory") as directory:
                directory.return_value.return_value = [dict(id="bob", enabled=True)]
                call("publish", name="Report", id=derived, spec=dict(members=["bob"], purpose="sales", reads=["Totals.id"]))
            shared, = call("list", "bob")["projects"]
            self.assertEqual(shared["warning"], "Upstream refresh failed")
            self.assertEqual(shared["sourceAt"], summary()["sourceAt"])
            self.assertFalse({"history", "connection", "transform"} & shared.keys())
            read = call("read", "bob", id=shared["id"], tool="describe", args={})
            self.assertEqual(read["warning"], shared["warning"])
            self.assertEqual(call("list")["projects"][0]["history"][0]["outcome"], "Schema change")
            registry.unlink()
            with self.assertRaises(projects.Refused):
                call("refresh", id=key)
            self.assertIn("200", str(call("read", id=key, tool="get", args=dict(object="Orders",key="1"))))

    @patch("users.directory")
    def test_materialize_and_schedule(self, directory):
        import refresh
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        key = projects.projects("issuer", "alice", create("Orders.csv", b"id,amount\n1,5\n2,8\n"))["id"]
        recipe = dict(input=key, object="Totals", key="id", sql="SELECT id, CAST(amount AS BIGINT) * 2 AS total FROM Orders")
        for who, sql in [("bob", recipe["sql"]), ("alice", "DELETE FROM Orders"), ("alice", "SELECT * FROM Orders WHERE false")]:
            with self.assertRaises(projects.Refused):
                call("create", who, name="Output", transform=dict(recipe, sql=sql))
        out = call("create", name="Output", transform=recipe)["id"]
        def output():
            return next(p for p in call("list")["projects"] if p["id"] == out)
        self.assertEqual(output()["transform"], recipe)
        def read():
            return str(call("read", id=out, tool="query", args=dict(sql="SELECT total FROM Totals", format="json", justification="check")))
        self.assertIn("16", read())
        for op, args in [("delete",dict(id=key)), ("schedule",dict(id=key,hours=1)), ("schedule",dict(id=out,hours=2))]:
            with self.assertRaises(projects.Refused):
                call(op, **args)
        call("schedule", id=out, hours=1)
        path = projects.ROOT / (projects.workspaces.identity("issuer","alice") + ".sqlite")
        def due(raw):
            with projects.closing(projects.sqlite3.connect(path)) as db, db:
                db.execute("update schedules set due='2000-01-01'")
                db.execute("update projects set files=? where id=?", (json.dumps(create("Orders.csv",raw)["files"]),key))
        due(b"id,amount\n1,25\n")
        account = dict(id="alice", enabled=False)
        directory.return_value.side_effect = lambda path: [account] if "first=0&" in path else []
        refresh.run("issuer")
        self.assertEqual(output()["status"], "Waiting")
        account["enabled"] = True
        refresh.run("issuer")
        self.assertEqual(output()["status"], "Succeeded")
        self.assertIn("50", read())
        due(b"id,amount\n1,bad\n")
        refresh.run("issuer")
        self.assertEqual(output()["status"], "Failed")
        event = output()["history"][0]
        self.assertEqual((event["trigger"], event["outcome"]), ("Scheduled", "SQL calculation failed"))
        self.assertIn("50", read())
        call("schedule", id=out, hours=0)
        self.assertNotIn("due",output())
        call("delete", id=out)
        call("delete", id=key)

    @patch("users.directory")
    def test_unavailable_owner(self, directory):
        import refresh
        directory.return_value.side_effect = lambda path: [dict(id=u, enabled=True) for u in ("a","b")] if "first=0&" in path else []
        for u in ("a","b"):
            (projects.ROOT / (projects.workspaces.identity("issuer",u)+".sqlite")).touch()
        with patch.object(refresh, "refresh_owner", side_effect=[projects.sqlite3.OperationalError("private"), None]) as run, patch("sys.stderr") as log:
            refresh.run("issuer")
            self.assertEqual(run.call_args.args[1], "b")
            self.assertNotIn("private", str(log.write.call_args_list))

    def test_connector_plans(self):
        import source_worker
        current = Path.cwd()
        os.chdir(projects.ROOT)
        try:
            base = dict(object="orders", key="id", fields=["id","price"], schema="shop")
            env = {}
            def plan(kind, **extra):
                return source_worker.prepare(dict(base,kind=kind,**extra), env)
            with self.assertRaises(ValueError):
                plan("postgres", url="postgres://db/shop")
            self.assertEqual(plan("postgres", url="postgres://db/shop?sslmode=verify-full")[0], "postgres://source")
            self.assertEqual(plan("mysql", url="mysql://db/shop")[0], "mysql://source")
            self.assertEqual(plan("sheets", spreadsheet="doc",account={})[-1], "orders=id")
            self.assertEqual(Path("account.json").stat().st_mode & 0o777, 0o600)
            self.assertIsNone(plan("s3",url="s3://example/orders.parquet",AWS_REGION="test",
                                   AWS_ACCESS_KEY_ID="key",AWS_SECRET_ACCESS_KEY="private"))
            self.assertNotIn("private",Path("ontology.yaml").read_text())
        finally:
            os.chdir(current)

class Pipelines(unittest.TestCase):
    def test_large_download(self):
        source = dict(source="./data/A.csv", key="id", properties={"id":{}})
        output = dict(sql="SELECT id, repeat('x', 100000) AS content FROM A", key="id",
                      properties={"id":{},"content":{}}, materialize=dict(target="sqlite://./output/out.db#B"))
        model = dict(objects=dict(A=source,B=output), purposes=dict(local=dict(reads=["*"])), actions={})
        csv = "id\n" + "".join(f"{i}\n" for i in range(95))
        run = projects.worker if os.getenv("TEST_PROJECT_DOCKER") else local_worker
        artifact = run(dict(ontology=json.dumps(model), files={"A.csv":base64.b64encode(csv.encode()).decode()},
                            artifact="sqlite"))
        self.assertGreater(len(base64.b64decode(artifact["data"])), 8*1024*1024)

    def test_pipeline(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(projects, "ROOT", root))
        if not os.getenv("TEST_PROJECT_DOCKER"):
            self.enterContext(patch.object(projects, "worker", local_worker))
        def call(op, who="alice", **kw):
            return projects.projects("issuer", who, dict(operation=op, **kw))
        files = {"Orders.csv":b"id,product,qty\n1,1,2\n2,2,1\n3,1,4\n","Products.csv":b"id,region\n1,East\n2,West\n"}
        key = call("create", name="Store",files={n:base64.b64encode(raw).decode() for n,raw in files.items()},keys=["Orders=id","Products=id"])["id"]
        spec = dict(source="Orders",steps=[
            dict(kind="filter",field="qty",op=">",numeric=True,value="1"),
            dict(kind="join",join="LEFT",table="Products",left="product",right="id",field="region",alias="area"),
            dict(kind="aggregate",group="area",fn="SUM",field="qty",alias="units"),
            dict(kind="sql",sql="SELECT area, CAST(units AS BIGINT) AS total FROM stage3")])
        with self.assertRaises(projects.Refused):
            call("sample","bob",id=key,pipeline=spec)
        with self.assertRaises(projects.Refused):
            call("sample",id=key,pipeline=dict(source="Orders",steps=[dict(kind="sql",sql="DELETE FROM Orders")]))
        result = call("sample",id=key,pipeline=spec)
        self.assertEqual(str(result["rows"][0]["total"]), "6")
        out = call("create",name="Output",transform=dict(input=key,object="Totals",key="area"),pipeline=spec)["id"]
        self.assertEqual(next(p for p in call("list")["projects"] if p["id"]==out)["pipeline"],spec)
        call("refresh",id=out)
        with self.assertRaises(projects.Refused):
            call("exportPipeline","bob",id=out,destination="sqlite")
        (root/"data").mkdir()
        (root/"output").mkdir()
        for name,raw in files.items():
            (root/"data"/name).write_bytes(raw)
        for destination,filename in [("parquet","Totals.parquet"),("sqlite","results.db")]:
            policy=call("exportPipeline",id=out,destination=destination)["yaml"]
            artifact=call("buildPipeline",id=out,destination=destination)
            self.assertEqual(artifact["name"],filename)
            self.assertTrue(base64.b64decode(artifact["data"]).startswith(b"PAR1" if destination=="parquet" else b"SQLite"))
            if not os.getenv("TEST_PROJECT_DOCKER"):
                (root/"ontology.yaml").write_text(policy)
                subprocess.run(["onto","build","--all","--verify"],cwd=root,check=True,stdout=subprocess.DEVNULL)
                self.assertTrue((root/"output"/filename).is_file())
        registry=root/"writers.json"
        registry.write_text(json.dumps(dict(sales=dict(issuer="issuer",subjects=["alice"],
            target="s3://example/totals.parquet",env=dict(AWS_SECRET_ACCESS_KEY="private-key")))))
        registry.chmod(0o600)
        with patch.object(projects.connected,"WRITERS",registry):
            catalog=call("list")
            self.assertNotIn("private-key",json.dumps(catalog))
            self.assertFalse(call("list","bob")["writers"])
            at=next(p for p in catalog["projects"] if p["id"]==out)["revision"]
            args=dict(id=out,destination="sales",pin=catalog["writers"]["sales"]["pin"],revision=at)
            with self.assertRaises(projects.Refused):
                call("publishPipeline",**dict(args,pin="old"))
            with self.assertRaises(projects.Refused):
                call("publishPipeline",**dict(args,revision="old"))
            build = projects.worker
            def writer(payload,network):
                self.assertTrue(network)
                self.assertNotIn("stage",payload["ontology"])
                self.assertEqual(list(payload["files"]),["Totals.json"])
                policy=json.loads(payload["ontology"])
                target=policy["objects"]["Totals"]["materialize"]
                self.assertEqual(target["target"],"s3://example/totals.parquet")
                target["target"]="output/Totals.parquet"
                reply=build(dict(files=payload["files"],ontology=json.dumps(policy),artifact="parquet"))
                return dict(published=reply["name"]=="Totals.parquet")
            with patch.object(projects,"worker",writer):
                self.assertTrue(call("publishPipeline",**args)["published"])
        call("delete",id=out)
