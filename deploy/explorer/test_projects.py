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

    def test_accounts_and_read_only_access(self):
        def call(req, who="alice"):
            return projects.projects("issuer", who, req)
        key = call(create("Orders.csv", b"id,amount\n1,450\n"))["id"]
        self.assertEqual(call(dict(operation="list"))["projects"], [dict(id=key, name="Inventory")])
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
