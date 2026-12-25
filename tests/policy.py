"""Run against the built binary, including the trusted action code before release."""

import hashlib
import json
import tarfile
from unittest.mock import patch
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import policy_action  # noqa: E402

BIN = Path(sys.argv[1]).resolve()
BASE = """objects:
  Item:
    source: nonexistent.csv
    key: id
    properties: {id: {}, phone: {tags: [identifier]}}
purposes:
  staff: {reads: [Item.*]}
"""
WIDER = BASE.replace("id: {}", "id: {}, email: {}")
SHARED = (ROOT / "deploy/ontology.yaml").read_text()
STRIPE = (ROOT / "examples/refunds/ontology.yaml").read_text()


def archive_check():
    # Exercise the same checksum boundary without downloading a future release.
    def fetch(command, **kwargs):
        member = Path("onto")
        member.write_bytes(b"fixture")
        with tarfile.open(command[command.index("-o") + 1], "w:gz") as tar:
            tar.add(member, "onto")
        member.unlink()

    with (
        patch.object(policy_action.platform, "machine", return_value="x86_64"),
        patch.object(sys, "platform", "linux"),
        patch.object(subprocess, "run", side_effect=fetch),
    ):
        os.environ["ONTO_SHA256"] = "0" * 64
        try:
            policy_action.download(Path.cwd())
        except ValueError:
            pass
        else:
            raise AssertionError("accepted mismatched archive")
        assert not Path("onto").exists()
        os.environ["ONTO_SHA256"] = hashlib.sha256(Path("release.tar.gz").read_bytes()).hexdigest()
    with (
        patch.object(policy_action.platform, "machine", return_value="x86_64"),
        patch.object(sys, "platform", "linux"),
        patch.object(subprocess, "run"),
    ):
        assert policy_action.download(Path.cwd()).read_bytes() == b"fixture"
    Path("onto").unlink()
    Path("release.tar.gz").unlink()


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def cli(*args, code=0):
    p = subprocess.run([BIN, *args], capture_output=True, text=True, timeout=30)
    assert p.returncode == code, (args, p)
    assert "private-subject" not in p.stdout + p.stderr
    if code == 2:
        assert p.stderr and not p.stdout
    return p.stdout


def commit(text):
    file.write_text(text)
    git("add", ".")
    git("-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "-qm", "fixture")
    return git("rev-parse", "HEAD")


def action(head, code):
    summary, outputs = Path("summary"), Path("outputs")
    summary.write_text("")
    outputs.write_text("")
    os.environ.update(ONTO_CANDIDATE=head, GITHUB_STEP_SUMMARY=str(summary), GITHUB_OUTPUT=str(outputs))
    result = policy_action.main(lambda _: BIN)
    assert result == code, (result, summary.read_text())
    assert ("expand=" in outputs.read_text()) == (code != 2)
    assert "private-subject" not in summary.read_text()
    return summary.read_text()


def diff(a, b, expand=0, reduce=0, uncertain=0):
    Path("old.yaml").write_text(a)
    file.write_text(b)
    data = json.loads(cli("diff", "--from", "old.yaml", "--check", "--json", code=int(bool(expand or uncertain))))
    assert data["summary"] == dict(expand=expand, reduce=reduce, uncertain=uncertain), data
    return data


with tempfile.TemporaryDirectory() as tmp:
    os.chdir(tmp)
    os.environ.update(ONTO_DIR="nested", ONTO_PROJECT="nested", GIT_CONFIG_GLOBAL=os.devnull)
    archive_check()
    git("init", "-q")
    file = Path("nested/ontology.yaml")
    file.parent.mkdir()
    file.write_text((ROOT / "examples/listings/ontology.yaml").read_text())
    a, b = "listing-maintenance", "agent-outreach"
    before = list(file.parent.iterdir())
    def compare(left, right):
        data = json.loads(cli("compare", left, right, "--json"))
        assert data["left"] == left and data["right"] == right
        rows = {(r["object"], r["kind"], r["name"]): (r["left"], r["right"]) for r in data["rows"]}
        assert list(rows) == sorted(rows) and len(rows) == len(data["rows"])
        return rows
    rows = compare(a, b)
    assert rows["Agent", "field", "phone"] == ("denied", "requires_justification")
    assert rows["Agent", "field", "name"] == ("allowed", "allowed")
    assert rows["Listing", "incoming", "agent"] == (True, False)
    assert rows["Listing", "action", "CorrectPrice"] == (True, False)
    assert compare(b, a) == {k: (y, x) for k, (x, y) in rows.items()}
    assert all(x == y for x, y in compare(a, a).values())
    assert "* action Listing.CorrectPrice (price)" in cli("compare", a, b)
    cli("compare", a, "missing", "--json", code=2)
    file.write_text(SHARED)
    cli("compare", "support", "support", code=2)
    file.write_text("invalid: [private-subject")
    cli("compare", a, b, code=2)
    assert list(file.parent.iterdir()) == before
    base = commit(BASE)
    os.environ["ONTO_BASE"] = base
    file.write_text(WIDER)
    before = git("status", "--porcelain")
    assert "Item.email" in cli("diff", "HEAD")
    assert cli("diff", "HEAD", "--json") == cli("diff", "HEAD", "--check", "--json", code=1)
    assert before == git("status", "--porcelain")
    assert "FAIL Item" in cli("doctor", code=1)
    cli("doctor", "--bogus", code=2)
    cli("diff", "--bad", code=2)
    cli("diff", "missing", code=2)
    file.unlink()
    file.symlink_to("absent")
    cli("diff", "HEAD", code=2)
    file.unlink()
    action(base, 0)
    wider = commit(WIDER)
    assert "Item.email" in action(wider, 1)
    file.with_name("onto.tests.yaml").write_text("cases: [{purpose: staff, read: Item.email, expect: allowed}]")
    cli("test")
    assert "reduce 1" in action(commit(BASE.replace("Item.*", "Item.id")), 0)
    assert "uncertain" in action(commit(BASE.replace("nonexistent", "private-subject")), 1)
    action(commit("private-subject: ["), 2)
    cli("diff", base, code=2)
    action("0" * 40, 2)
    os.environ["ONTO_PROJECT"] = "../nested"
    action(wider, 2)
    diff(BASE, BASE.replace("Item.*", "Item.phone, Item.id, Item.id"))
    diff(BASE, BASE.replace("staff:", "visitor:"), 2, 2)
    diff(
        BASE,
        BASE.replace(
            "purposes:", "  Other: {source: second.csv, key: id, properties: {id: {}}}\npurposes:"
        ).replace("Item.*", '"*"'),
        1,
    )
    scoped = SHARED.replace("tenant_key: tenant_id", "tenant_key: tenant_id\n    source_acl: readers")
    file.write_text(scoped.replace("support: {reads:", "support: {filters: {Order: {owner: subject}}, reads:"))
    explanation = cli("explain", "support", "Order.amount")
    assert "Field decision only" in explanation and "tenant, source ACL, subject filter" in explanation
    assert "readers" not in explanation and "alice" not in explanation
    tests = file.with_name("onto.tests.yaml")
    suite = """fixtures:
  Order:
    - {id: 1, tenant_id: north, owner: alice, readers: '["alice"]'}
    - {id: 1, tenant_id: south, owner: alice, readers: '[]'}
    - {id: 2, tenant_id: north, owner: alice, readers: '[]'}
    - {id: 3, tenant_id: south, owner: alice, readers: '["alice"]'}
    - {id: 4, tenant_id: north, owner: priya, readers: '["alice"]'}
cases:
  - {purpose: support, subject: alice, client_id: sales-bot, read: Order.amount, key: "1", expect: allowed}
  - {purpose: support, subject: alice, client_id: sales-bot, read: Order.amount, key: "2", expect: denied}
  - {purpose: support, subject: alice, client_id: sales-bot, read: Order.amount, key: "3", expect: denied}
  - {purpose: support, subject: alice, client_id: sales-bot, read: Order.amount, key: "4", expect: denied}
"""
    tests.write_text(suite)
    assert "alice" not in cli("test")
    tests.write_text(suite.replace("tenant_id:", "amount: 10, tenant_id:") +
                     '  - {purpose: support, action: CorrectAmount, key: "2", set: {amount: 20}, reason: fixture, expect: allowed}\n')
    cli("test")
    file.write_text(file.read_text().replace("amount > 0", "owner IS NOT NULL"))
    cli("test", code=1)
    file.write_text(scoped.replace("support: {reads:", "support: {filters: {Order: {owner: subject}}, reads:"))
    for bad in [suite.replace('key: "2"', 'key: "9"'), suite.replace("sales-bot", "unknown"),
                suite.replace("'[]'", "'invalid'"), suite.replace('["alice"]', '[]')]:
        tests.write_text(bad)
        cli("test", code=1)
    diff(SHARED, scoped, reduce=1)
    diff(scoped, SHARED, expand=1)
    diff(scoped, scoped.replace("source_acl: readers", "source_acl: colleagues"), uncertain=1)
    diff(SHARED, SHARED.replace("purposes: [support]", "purposes: [finance]"), 1, 1)
    diff(SHARED, SHARED.replace('rules: ["amount > 0"]', "rules: []"), 1)
    assert (
        diff(BASE, BASE.replace("identifier", "ordinary"), 1)["changes"][0]["before"] == "requires_justification"
    )
    assert diff(SHARED, SHARED + "# comment\n")["notices"] == ["pending_reviews_invalidated_on_activation"]
    diff(SHARED, SHARED.replace("50000", "500000"), 1)
    diff(SHARED, SHARED.replace("50000", "100"), reduce=1)
    diff(SHARED, SHARED.replace("amount > 50000", "amount * 2 > 1"), uncertain=1)
    diff(SHARED, SHARED.replace("tenant: north", "tenant: south", 1), uncertain=1)
    diff(
        SHARED,
        SHARED.replace("support: {reads:", "support: {filters: {Order: {private_owner: subject}}, reads:"),
        reduce=1,
    )
    assert any("mandatory_finance" in n for n in diff(STRIPE, STRIPE.replace("50000", "500000"))["notices"])
    diff(STRIPE.replace("50000", "10000"), STRIPE.replace("50000", "60000"), 1)
    assert not Path("nested/.onto").exists()
    os.chdir(ROOT)
print("Policy comparison and action passed")
