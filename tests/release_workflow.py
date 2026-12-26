"""Exercise release decisions without publishing or accessing credentials."""

import os
import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import release


class ReleaseTests(unittest.TestCase):
    def test_upgrade_baseline_is_a_supported_snapshot_reader(self):
        root = Path(__file__).resolve().parents[1]
        build = (root / ".github/workflows/build.yml").read_text()
        baseline, = re.findall(r"releases/download/v([0-9.]+)/\$ARCHIVE", build)
        capture = (root / "src/temporal/capture.rs").read_text()
        self.assertIn(f'"{baseline}"', capture.split("matches!(m.reader.as_str(),", 1)[1].split(")", 1)[0])

    @patch("scripts.release.api")
    def test_reuse_only_verified_main_artifacts(self, api):
        run = dict(
            id=42, head_branch="main", event="push", head_sha="abc", status="completed", conclusion="success"
        )
        artifacts = [dict(name=f"onto-{p}", expired=False) for p in release.PLATFORMS]
        responses = {
            "actions/workflows/ci.yml/runs?branch=main&event=push&head_sha=abc": dict(workflow_runs=[run]),
            "actions/workflows/ci.yml/runs?branch=main&event=push&head_sha=def": dict(workflow_runs=[run]),
            "actions/runs/42/artifacts": dict(artifacts=artifacts),
        }
        api.side_effect = responses.__getitem__
        self.assertEqual(release.lookup("abc"), "42")
        self.assertEqual(release.lookup("def"), "")
        for key, invalid in (("head_branch", "other"), ("event", "pull_request")):
            with patch.dict(run, {key: invalid}):
                self.assertEqual(release.lookup("abc"), "")
        for conclusion in ("failure", "cancelled", "timed_out"):
            with patch.dict(run, conclusion=conclusion), self.assertRaisesRegex(RuntimeError, f"42.*{conclusion}"):
                release.lookup("abc")
        with patch.dict(run, status="in_progress"), patch("subprocess.run") as wait:
            responses["actions/runs/42"] = dict(conclusion="success")
            self.assertEqual(release.lookup("abc"), "42")
            wait.assert_called_once()
            responses["actions/runs/42"] = dict(conclusion="failure")
            with self.assertRaisesRegex(RuntimeError, "42.*failure"):
                release.lookup("abc")
        artifacts[0]["expired"] = True
        self.assertEqual(release.lookup("abc"), "")
        artifacts.pop(0)
        self.assertEqual(release.lookup("abc"), "")

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        for name in release.ARCHIVES:
            archive = self.directory / name
            archive.write_bytes(name.encode())
            (self.directory / (name + ".sha256")).write_text(f"{release.digest(archive)}  {name}\n")
        self.assets = [dict(name=k, digest=v) for k, v in release.verify(self.directory).items()]

    @patch.dict(os.environ, GITHUB_REPOSITORY="datashaman/onto")
    @patch("scripts.release.gh")
    @patch("scripts.release.api")
    @patch("scripts.release.published")
    def test_publish_and_retry(self, view, api, gh):
        tag = "v1.2.3"
        draft = dict(isDraft=True, assets=self.assets)
        live = dict(isDraft=False, assets=self.assets)
        api.return_value = []
        view.side_effect = [dict(isDraft=True, assets=[]), draft, live]
        release.publish(tag, "42", self.directory)
        self.assertEqual(
            [c.args[1] for c in gh.call_args_list], ["download", "download", "create", "upload", "edit"]
        )
        api.return_value = [dict(tag_name=tag)]
        view.side_effect = [live, live]
        gh.reset_mock()
        release.publish(tag, "42", self.directory)
        self.assertEqual([c.args[1] for c in gh.call_args_list], ["download", "download"])
        view.side_effect = [dict(isDraft=True, assets=self.assets[:1]), draft, live]
        release.publish(tag, "42", self.directory)
        self.assertEqual(len(gh.call_args_list[-2].args[3:]), 3)
        self.assets[0]["digest"] = "bad"
        view.side_effect = [draft]
        with self.assertRaises(ValueError):
            release.publish(tag, "42", self.directory)
        (self.directory / release.ARCHIVES[0]).write_bytes(b"corrupt")
        with self.assertRaises(ValueError):
            release.verify(self.directory)

    def test_formula(self):
        text = "".join(
            f'    url "https://github.com/datashaman/onto/releases/download/v0.4.0/{name}"\n    sha256 "{"0" * 64}"\n'
            for name in release.ARCHIVES
        )
        live = dict(tagName="v0.5.0", isDraft=False, assets=self.assets)
        updated = release.formula(text, "v0.5.0", live)
        self.assertEqual(updated.count("v0.5.0"), 2)
        self.assertEqual(release.formula(updated, "v0.5.0", live), updated)
        for asset in self.assets:
            if asset["name"].endswith(".gz"):
                self.assertIn(asset["digest"][7:], updated)
        with self.assertRaises(ValueError):
            release.formula(updated, "v0.4.0", dict(live, tagName="v0.4.0"))
        with self.assertRaises(ValueError):
            release.formula(text, "v0.5.0", dict(live, isDraft=True))
