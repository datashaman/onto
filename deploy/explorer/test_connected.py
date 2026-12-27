import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from cryptography.fernet import Fernet
import connected
import projects
from test_projects import local_worker


class Connections(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(projects, "ROOT", root))
        self.enterContext(patch.multiple(connected, FOLDERS=root, TARGETS=root/"targets", KEY=root/"secret"))
        connected.KEY.write_bytes(Fernet.generate_key())
        connected.KEY.chmod(0o600)
        self.entry = dict(issuer="issuer", subjects=["alice"], kind="files")
        self.save()
        self.folder = root/"sales"
        self.folder.mkdir()
        self.folder.chmod(0o755)
        self.file = self.folder/"Orders.csv"
        self.file.write_text("id,amount,region\n1,45,east\n2,60,west\n")
        self.file.chmod(0o644)
        if not os.getenv("TEST_PROJECT_DOCKER"):
            def run(payload, inputs=None):
                if inputs:
                    payload["liveSource"] = [str(inputs)]
                return local_worker(payload)
            self.enterContext(patch.object(projects, "worker", run))

    def save(self):
        connected.TARGETS.write_text(json.dumps(dict(sales=self.entry)))
        connected.TARGETS.chmod(0o600)

    def call(self, op, who="alice", **kw):
        return projects.projects("issuer", who, dict(operation=op, pin=connected.pin(self.entry), **kw))

    def test_cloud_sources(self):
        for kind in ("s3", "sheets"):
            self.entry.update(kind=kind, object="Orders", key="id", fields=["id","amount"],
                              identifiers=["amount"], url="s3://example/orders.parquet",
                              AWS_REGION="us-east-1", AWS_ACCESS_KEY_ID="example", AWS_SECRET_ACCESS_KEY="secret")
            self.save()
            def cloud(payload, network):
                self.assertTrue(network)
                self.assertEqual(payload["sourceEntry"]["kind"],kind)
                if "ontology" in payload:
                    return dict(result={})
                if kind == "s3":
                    return local_worker(payload)
                return dict(ontology=json.dumps(dict(objects=dict(Orders=dict(key="id",
                    source="sheets://source/0",properties=dict(id={},amount={},private={}))))))
            with patch.object(projects,"worker",cloud):
                revision=self.call("inspect",target="sales")
                self.assertEqual(revision["objects"]["Orders"]["fields"],["id","amount"])
                self.assertEqual(revision["objects"]["Orders"]["identifiers"],["amount"])
                self.assertNotIn("secret",json.dumps(revision))
                key=self.call("register",target="sales",datasets=["Orders"],revision=revision["revision"],name=kind)["id"]
                self.call("read",id=key,tool="describe",args={})
                self.entry["object"]="Replaced"
                self.save()
                with self.assertRaises(projects.Refused):
                    self.call("read",id=key,tool="describe",args={})

    def test_live(self):
        with self.assertRaises(projects.Refused):
            self.call("inspect", "bob", target="sales")
        info = self.call("inspect", target="sales")
        self.assertEqual(info["objects"]["Orders"]["key"], "id")
        spec = dict(target="sales", revision=info["revision"], datasets=["Orders"])
        with self.assertRaises(projects.Refused):
            self.call("register", **dict(spec,revision="old"),name="Store")
        self.assertEqual(len(self.call("preview", **spec)["rows"]),2)
        key = self.call("register", **spec,name="Store")["id"]
        import io, zipfile, base64
        alias = "live:"+key+":Orders"
        self.assertIn(alias,self.call("list")["nativeInputs"])
        data = io.BytesIO()
        with zipfile.ZipFile(data,"w") as archive:
            archive.writestr("ontology.yaml","""
objects:
  Orders:
    source: connections/live/Orders.json
    key: id
    properties: {id: {}, amount: {}, region: {}}
purposes:
  local: {reads: ["Orders.*"]}
actions: {}
""")
        args = dict(name="Live ZIP",native=base64.b64encode(data.getvalue()).decode(),purpose="local",aliases=[alias])
        with self.assertRaises(projects.Refused):
            self.call("create","bob",**args)
        native = self.call("create",**args)["id"]
        self.file.write_text("id,amount,region\n1,555,east\n2,666,west\n")
        query = dict(tool="query",args=dict(sql="SELECT * FROM Orders",format="json"))
        self.assertIn("555",str(self.call("read", id=key, **query)))
        self.assertIn("555",str(self.call("read", id=native, **query)))
        with patch("workspaces.members", return_value={"bob":connected.workspaces.identity("issuer","bob")}):
            self.call("publish",id=key,name="East",spec=dict(purpose="sales",members=["bob"],
                      reads=["Orders.id","Orders.amount"],column="region",value="east"))
        view, = self.call("list","bob")["projects"]
        result = str(self.call("read","bob", id=view["id"], **query))
        self.assertIn("555", result)
        self.assertNotIn("666", result)
        out = self.call("create",name="Copy",transform=dict(input=key,object="Sales",key="id"),
                        pipeline=dict(source="Orders",steps=[]))["id"]
        self.file.write_text("id,amount,region\n1,777,east\n2,666,west\n")
        self.call("refresh",id=out)
        self.assertIn("777",str(self.call("read",id=out,tool="get",args=dict(object="Sales",key="1"))))
        self.entry["subjects"] = []
        self.save()
        with self.assertRaises(projects.Refused):
            self.call("read","bob",id=view["id"], **query)
        with self.assertRaises(projects.Refused):
            self.call("refresh",id=out)
        with self.assertRaises(projects.Refused):
            self.call("read",id=native,**query)
        self.call("delete",id=native)
        self.call("delete",id=out)
        self.call("delete",id=key)
        self.assertFalse(self.call("list","bob")["projects"])

    def test_credentials(self):
        self.entry.update(kind="postgres",host="db.example.org",database="shop",schema="public")
        self.save()
        auth = dict(target="sales", username="user",password="secret@/word?x")
        with patch.object(projects,"worker",return_value=dict(ontology='{"objects":{"T":{"key":"id","properties":{"id":{}}}}}')) as run:
            spec = self.call("inspect",**auth)
            key = self.call("register",name="Store",datasets=["T"],revision=spec["revision"],**auth)["id"]
            self.call("read",id=key,tool="describe",args={})
            self.assertEqual(run.call_args.args[0]["env"]["SOURCE_DATABASE_URL"],
                "postgres://user:secret%40%2Fword%3Fx@db.example.org:5432/shop?sslmode=verify-full")
            self.assertNotIn(b"secret",next(projects.ROOT.glob("*.sqlite")).read_bytes())
            self.assertNotIn("secret",str(self.call("list")))
            self.call("rotate",id=key,**dict(auth,password="new-password"))
            self.call("read",id=key,tool="describe",args={})
            self.assertIn("new-password",run.call_args.args[0]["env"]["SOURCE_DATABASE_URL"])
            self.entry["host"]="other.example.org"
            self.save()
            run.reset_mock()
            with self.assertRaises(projects.Refused):
                self.call("read",id=key,tool="describe",args={})
            with self.assertRaises(projects.Refused):
                projects.projects("issuer","alice",dict(operation="inspect",pin="stale",**auth))
            run.assert_not_called()

    @patch("public_db.routes")
    @patch("public_db.socket.getaddrinfo")
    def test_public(self, resolve, routes):
        import socket
        addr = lambda ip: (socket.AF_INET,socket.SOCK_STREAM,6,"",(ip,5432))
        route = dict(dev="eth0",gateway="gateway")
        routes.return_value = [route]
        entry = dict(kind="postgres", host="db.example.org", port=6432,database="store",schema="public")
        auth = dict(target=":"+json.dumps(entry),username="reader",password="example")
        public = addr("1.1.1.1")
        with patch.object(projects,"worker",return_value=dict(ontology='{"objects":{"T":{"key":"id","properties":{"id":{}}}}}')) as run:
            for ip in ["127.0.0.1","10.0.0.1","169.254.169.254","100.64.0.1","168.63.129.16","::1","224.0.0.1"]:
                resolve.return_value = [public,addr(ip)]
                with self.assertRaises(projects.Refused):
                    self.call("inspect",**auth)
            resolve.return_value = [public]
            routes.side_effect = [[dict(dev="lo")],[route]]
            with self.assertRaises(projects.Refused):
                self.call("inspect",**auth)
            run.assert_not_called()
            routes.side_effect = None
            info = self.call("inspect",**auth)
            self.assertEqual(run.call_args.kwargs,dict(public=("db.example.org",("1.1.1.1",6432))))
            self.assertTrue(run.call_args.args[0]["env"]["SOURCE_DATABASE_URL"].endswith("@db.example.org:15432/store?sslmode=verify-full"))
            key = self.call("register",**auth,revision=info["revision"],name="Store",datasets=["T"])["id"]
            resolve.return_value = [addr("192.168.0.1")]
            run.reset_mock()
            with self.assertRaises(projects.Refused):
                self.call("read",id=key,tool="describe",args={})
            run.assert_not_called()

    def test_relay(self):
        import socket
        import relay
        with socket.socket() as db:
            db.bind(("127.0.0.1",0))
            db.listen()
            db.settimeout(3)
            with relay.listen(str(self.folder/"db.sock"),db.getsockname()) as path, \
                 relay.listen(("127.0.0.1",0),path) as local, socket.create_connection(local,timeout=3) as client:
                with db.accept()[0] as peer:
                    peer.settimeout(3)
                    peer.sendall(b"server")
                    self.assertEqual(client.recv(6),b"server")
                    client.sendall(b"client")
                    self.assertEqual(peer.recv(6),b"client")
