import io
import json
import os
import tempfile
import unittest
from unittest.mock import patch

import admin

RAW = """security:
  issuer: https://id.example
  resource: https://example/mcp
  assignments:
    - {subject: operator, client_id: explorer, workspace: east, tenant: a, purpose: sales}
    - {subject: robot, client_id: cli, tenant: b, purpose: sales}
# untouched
objects:
  Order:
    properties: {id: {}, name: {tags: [identifier]}}
purposes:
  sales: {reads: ['Order.*']}
  basic: {reads: [Order.id]}
"""


class Console(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        previous = os.getcwd()
        self.addCleanup(os.chdir, previous)
        os.chdir(folder.name)
        admin.PRIVATE.mkdir()
        admin.POLICY.parent.mkdir()
        admin.POLICY.write_text(RAW)
        for name in ["client_id", "client_secret"]:
            (admin.PRIVATE / name).write_text("test")
        self.enterContext(patch.dict(os.environ, ADMIN_SUBJECTS="operator", ISSUER="https://id.example",
                                     MANAGED_SUBJECTS=""))
        self.claims = dict(active=True, sub="operator", iss="https://id.example", client_id=admin.CLIENT,
                           aud=["https://example/mcp"], scope="onto:use", exp=9999999999)
        self.enterContext(patch("admin.urlopen", side_effect=lambda *a, **kw: io.BytesIO(json.dumps(self.claims).encode())))
        def directory(path="", data=None, method=None):
            if data:
                return "new-user"
            return [dict(id=k, username=k, enabled=True) for k in ["operator", "new-user", "unmanaged"]] if "first=0&" in path else []
        self.enterContext(patch("users.directory", return_value=directory))
        self.enterContext(patch("admin.subprocess.run"))
        self.activate = self.enterContext(patch("admin.activate"))
        self.rev = self.call("list")["revision"]

    def call(self, operation, target=None, **args):
        req = dict(operation=operation, target=target, revision=getattr(self, "rev", ""), **args)
        with patch("sys.stdin") as stdin:
            stdin.buffer = io.BytesIO(json.dumps(dict(token="example", request=req)).encode())
            return admin.main()

    def test_login(self):
        for key, value in dict(active=False, sub="other", client_id="cli", scope="", exp=0, aud="other").items():
            with patch.dict(self.claims, {key: value}), self.assertRaises(admin.Refused):
                self.call("list")
        for name in ["operator", "unmanaged"]:
            with self.assertRaises(admin.Refused):
                self.call("disable", name)

    def test_grants(self):
        pw = self.call("create", "alice")["password"]
        self.assertNotIn(pw, json.dumps(self.call("list")))
        self.assertIn("password", self.call("reset", "new-user"))
        self.assertEqual(self.call("list")["purposes"]["basic"]["fields"], ["Order.id"])
        for key, tenant in [("east", "b"), ("west", "unknown"), ("bad name", "a")]:
            with self.assertRaises(admin.Refused):
                self.call("grant", "new-user", workspace=key, tenant=tenant, purpose="basic")
        self.call("grant", "new-user", workspace="west", tenant="b", purpose="basic")
        self.assertIn("# untouched", admin.POLICY.read_text())
        with self.assertRaises(admin.Refused):
            self.call("revoke", "new-user", workspace="west")
        self.rev = self.call("list")["revision"]
        self.call("revoke", "new-user", workspace="west")
        self.assertEqual(admin.yaml.safe_load(admin.POLICY.read_text()), admin.yaml.safe_load(RAW))
        self.assertEqual(self.activate.call_count, 2)

    def test_rollback(self):
        self.call("create", "alice")
        self.activate.side_effect = [admin.Refused(), None]
        with self.assertRaises(admin.Refused):
            self.call("grant", "new-user", workspace="east", tenant="a", purpose="basic")
        self.assertEqual(admin.POLICY.read_text(), RAW)
        self.assertEqual(self.call("list")["audit"][0]["outcome"], "failed")
