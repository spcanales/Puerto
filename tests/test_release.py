import hashlib
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts import arm64 as arm
from scripts.release import PACKAGES, SUMS, Release, jobs, main, publish, version


def asset(data):
    return {"state": "uploaded", "size": len(data),
            "digest": "sha256:" + hashlib.sha256(data).hexdigest()}


class FakeRelease(Release):
    def __init__(self):
        self.remote = {}
        self.writes = []
        super().__init__("v1.2.3", "example/puerto")

    def api(self, path):
        if path.startswith("git/"):
            return {"object": {"type": "commit", "sha": "abc"}}
        return {"tag_name": self.tag, "id": 10, "draft": False, "published_at": "now",
                "assets": [dict(name=n, **asset(data)) for n, data in self.remote.items()]}

    def upload(self, *args):
        assert args[:2] == ("release", "upload")
        file = Path(args[3])
        if file.name in self.remote:
            assert file.name == SUMS and "--clobber" in args
        self.remote[file.name] = file.read_bytes()
        self.writes.append(file.name)


class ArmRunsTests(unittest.TestCase):
    job = dict(name="Compilar ARM64 (native)", status="queued", conclusion=None,
               runner_id=None, runner_name=None, steps=[], created_at="1970-01-01T00:00:00Z",
               started_at="1970-01-01T00:00:01Z")

    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.output = Path(temp.name) / "outputs"
        self.summary = Path(temp.name) / "summary"
        env = patch.dict(os.environ, GITHUB_REPOSITORY="example/puerto", GITHUB_RUN_ID="11",
                         GITHUB_RUN_ATTEMPT="1", GITHUB_REF_NAME="main", GITHUB_SHA="abc",
                         TAG="v1.2.3", SOURCE_SHA="def", TARGET="all", RELEASE_ID="88",
                         MAC_MODE="native", MODE="test", PARENT="123-2", PEER="22",
                         GITHUB_OUTPUT=str(self.output), GITHUB_STEP_SUMMARY=str(self.summary))
        env.start()
        self.addCleanup(env.stop)
        sleep = patch.object(arm.time, "sleep")
        self.sleep = sleep.start()
        self.addCleanup(sleep.stop)

    def test_start_leaves_immediately_with_link_and_no_polling(self):
        with patch.object(arm, "api", return_value=dict(workflow_run_id=22, html_url="link")) as api:
            arm.main("start")
            api.assert_called_once_with("workflows/arm64.yml/dispatches",
                                        dict(ref="main", inputs=dict(parent="11-1", mode="native",
                                             tag="v1.2.3", source="def", release="88",
                                             operation="test", native="")))
        self.assertEqual(self.output.read_text(), "run=22\n")
        self.assertIn("(link)", self.summary.read_text())
        self.sleep.assert_not_called()

    def test_manual_cross_does_not_start_native(self):
        with patch.dict(os.environ, TARGET="macos-arm64-cross", MODE="recover"), \
                patch.object(arm, "api", return_value=dict(workflow_run_id=22, html_url="link")) as api:
            arm.main("start")
            self.assertEqual(api.call_count, 1)
            inputs = api.call_args.args[1]["inputs"]
            self.assertEqual((inputs["mode"], inputs["operation"], inputs["native"]), ("cross", "recover", ""))
        self.sleep.assert_not_called()

    def test_timer_checks_only_the_native_build_once_at_five_minutes(self):
        self.assertFalse(arm.needs_backup(self.job, 299))
        self.assertTrue(arm.needs_backup(self.job, 300))
        answers = [{"jobs": [dict(name="Temporizador"), self.job]}, dict(workflow_run_id=22, html_url="link")]
        with patch.object(arm.time, "time", return_value=300), patch.object(arm, "api", side_effect=answers) as api:
            arm.main("backup")
            self.assertEqual(api.call_count, 2)
            self.assertEqual(api.call_args_list[0].args, ("runs/11/attempts/1/jobs",))
            api.assert_called_with("workflows/arm64.yml/dispatches",
                                   dict(ref="main", inputs=dict(parent="123-2", mode="cross",
                                        tag="v1.2.3", source="def", release="88", operation="test", native="11")))
        self.assertEqual(self.output.read_text(), "run=22\n")
        self.sleep.assert_not_called()

    def test_no_backup_for_assigned_or_completed_build(self):
        for change in [dict(runner_id=7), dict(runner_name="Mac"), dict(steps=[{}]),
                       dict(status="in_progress"), dict(status="completed", conclusion="success"),
                       dict(status="completed", conclusion="failure", runner_id=7)]:
            with patch.object(arm, "api", return_value={"jobs": [dict(self.job, **change)]}) as api:
                arm.main("backup")
                api.assert_called_once_with("runs/11/attempts/1/jobs")
        self.assertFalse(self.output.exists())
        self.sleep.assert_not_called()

    def test_assignment_failed_before_receiving_a_mac(self):
        for reason in ("cancelled", "failure", "timed_out"):
            failed = dict(self.job, status="completed", conclusion=reason)
            self.assertTrue(arm.needs_backup(failed, 300))
            self.assertFalse(arm.needs_backup(dict(failed, runner_id=7), 300))

    def test_missing_timer_or_ambiguous_job_never_requests_an_early_mac(self):
        for jobs in ([], [self.job, self.job], [self.job]):
            with patch.object(arm.time, "time", return_value=30), \
                    patch.object(arm, "api", return_value={"jobs": jobs}) as api:
                with self.assertRaises((ValueError, RuntimeError)):
                    arm.main("backup")
                self.assertEqual(api.call_count, 1)
        self.sleep.assert_not_called()

    def test_no_recursive_or_duplicate_backup(self):
        for env in (dict(GITHUB_RUN_ATTEMPT="2"), dict(MAC_MODE="cross")):
            with patch.dict(os.environ, **env), patch.object(arm, "api") as api:
                with self.assertRaises(ValueError):
                    arm.main("backup")
                api.assert_not_called()

    @staticmethod
    def state(mode="cross", **changes):
        data = dict(id=22, run_attempt=1, head_sha="abc", status="in_progress",
                    event="workflow_dispatch", path=".github/workflows/arm64.yml",
                    display_title=f"ARM64 · {mode} · v1.2.3 · 123-2")
        return dict(data, **changes)

    @staticmethod
    def artifact(mode="native", **changes):
        item = dict(name=arm.ARTIFACTS[mode], expired=False, size_in_bytes=7)
        return {"artifacts": [dict(item, **changes)]}

    def test_winner_cancels_only_the_peer_still_queued_or_running(self):
        for mode, peer in (("native", "cross"), ("cross", "native")):
            for status in ("queued", "in_progress", "completed"):
                job = dict(name=f"Compilar ARM64 ({peer})", status=status)
                answers = [self.artifact(mode), self.state(peer), {"jobs": [job]}, {}]
                with patch.dict(os.environ, MAC_MODE=mode), patch.object(arm, "api", side_effect=answers) as api:
                    arm.main("cancel")
                    calls = [c.args for c in api.call_args_list]
                    self.assertEqual(calls[0], ("runs/11/artifacts",))
                    self.assertEqual(calls[2], ("runs/22/attempts/1/jobs",))
                    self.assertEqual(calls[3:], [] if status == "completed" else [("runs/22/cancel", {})])
        self.sleep.assert_not_called()

    def test_missing_or_invalid_artifact_never_cancels(self):
        for files in ({"artifacts": []}, self.artifact(expired=True),
                      self.artifact(name="other"), self.artifact(size_in_bytes=0)):
            with patch.object(arm, "api", return_value=files) as api:
                with self.assertRaises(ValueError):
                    arm.main("cancel")
                self.assertTrue(all(c.args == ("runs/11/artifacts",) for c in api.call_args_list))

    def test_never_cancel_self_parent_foreign_run_or_rerun(self):
        for invalid in ("123", "11", "0", "abc"):
            with patch.dict(os.environ, PEER=invalid), patch.object(arm, "api") as api:
                with self.assertRaises(ValueError):
                    arm.main("cancel")
                api.assert_not_called()
        for change in (dict(id=99), dict(run_attempt=2), dict(path="release.yml"),
                       dict(event="push"), dict(head_sha="other"), dict(display_title="another")):
            with patch.object(arm, "api", side_effect=[self.artifact()] + [self.state(**change)] * 3) as api:
                with self.assertRaises(ValueError):
                    arm.main("cancel")
                self.assertTrue(all(len(c.args) == 1 for c in api.call_args_list))

    def test_retry_get_but_never_duplicate_a_dispatch(self):
        failure = subprocess.TimeoutExpired("gh", 20)
        with patch.object(arm.subprocess, "check_output", side_effect=[failure, b"{}", failure]) as gh:
            self.assertEqual(arm.api("runs/11"), {})
            with self.assertRaises(subprocess.TimeoutExpired):
                arm.main("start")
            self.assertEqual(gh.call_count, 3)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        env = patch.dict(os.environ, {"GITHUB_STEP_SUMMARY": ""})
        env.start()
        self.addCleanup(env.stop)
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.release = FakeRelease()
        self.names = self.release.names
        uploader = patch("scripts.release.gh", self.release.upload)
        uploader.start()
        self.addCleanup(uploader.stop)

    def make(self, key):
        file = self.root / ("puerto-" + key) / self.names[key]
        file.parent.mkdir()
        file.write_bytes(key.encode())

    def pending(self):
        return [row["id"] for row in jobs(self.names, self.release.assets, "all", "recover")]

    def test_version_and_targets(self):
        self.assertEqual(version("v1.2.3-rc.1"), "1.2.3-rc.1")
        for tag in ("../bad", "v1.2", "latest", "v01.2.3", "1.2.3\nextra"):
            with self.assertRaises(ValueError):
                version(tag)
        self.assertEqual(len(self.pending()), 7)
        self.assertEqual(len(set(self.names.values())), len(PACKAGES))
        with self.assertRaises(ValueError):
            jobs(self.names, {}, "not-a-runner", "recover")

    def test_macos_runners_are_native_and_distinct(self):
        mac = {r["id"]: (r["runner"], r["arch"]) for r in
               jobs(self.names, {}, "all", "test") if r["os"] == "macos"}
        self.assertEqual(mac, {"macos-arm64": ("macos-26", "arm64"),
                               "macos-x86_64": ("macos-15-intel", "x86_64")})

    def test_cross_recovery_is_scoped_and_skips_existing_arm64(self):
        rows = jobs(self.names, {}, "macos-arm64-cross", "recover")
        self.assertEqual([row["id"] for row in rows], ["macos-arm64"])
        present = {"macos-arm64": asset(b"zip")}
        assets = {self.names[k]: a for k, a in present.items()}
        self.assertFalse(jobs(self.names, assets, "macos-arm64-cross", "recover"))
        self.assertEqual(rows, jobs(self.names, assets, "macos-arm64-cross", "test"))

    def test_late_arm64_upload_preserves_the_first_zip_and_checksums(self):
        key = "macos-arm64"
        archive = self.root / self.names[key]
        archive.write_bytes(b"cross")
        publish(self.release, [key], "recover", self.root)
        original = self.release.remote.copy()
        self.release.writes.clear()
        archive.write_bytes(b"native")
        publish(self.release, [key], "recover", self.root)
        self.assertEqual(self.release.remote, original)
        self.assertFalse(self.release.writes)

    def test_publish_before_apple_and_reconcile_on_completion(self):
        for k in self.names:
            self.make(k)
        apple = "macos-arm64"
        others = [k for k in self.names if k != apple]
        publish(self.release, others, "recover", self.root)
        self.assertEqual(self.pending(), [apple])
        self.assertEqual(len(self.release.remote[SUMS].splitlines()), 6)
        self.release.writes.clear()
        publish(self.release, [apple], "recover", self.root)
        self.assertEqual(self.release.writes, [self.names[apple], SUMS])
        self.assertEqual(len(self.release.remote[SUMS].splitlines()), 7)
        self.release.writes.clear()
        publish(self.release, [apple], "recover", self.root)
        self.assertFalse(self.release.writes)

    def test_partial_failure_and_resume(self):
        for key in self.names:
            if key != "debian-arm64":
                self.make(key)
        with self.assertRaisesRegex(RuntimeError, "debian-arm64"):
            publish(self.release, list(self.names), "recover", self.root)
        self.assertEqual(len(self.release.remote[SUMS].splitlines()), 6)
        self.assertEqual(self.pending(), ["debian-arm64"])
        self.release.writes.clear()
        self.make("debian-arm64")
        publish(self.release, self.pending(), "recover", self.root)
        self.assertEqual(self.release.writes, [self.names["debian-arm64"], SUMS])
        self.assertEqual(len(self.release.remote[SUMS].splitlines()), 7)
        self.assertFalse(self.pending())
        self.release.writes.clear()
        publish(self.release, list(self.names), "recover", self.root)
        self.assertEqual(self.release.writes, [])
        del self.release.remote[SUMS]
        self.release.refresh()
        publish(self.release, [], "recover", self.root)
        self.assertEqual(self.release.writes, [SUMS])

    def test_single_artifact_extracted_directly_by_github(self):
        for key in ("source", "macos-arm64"):
            file = self.root / self.names[key]
            file.write_bytes(key.encode())
            publish(self.release, [key], "test", self.root)
            self.assertNotIn(self.names[key], self.release.remote)
            publish(self.release, [key], "recover", self.root)
            self.assertEqual(self.release.remote[self.names[key]], key.encode())
            file.unlink()
        self.assertEqual(len(self.release.remote[SUMS].splitlines()), 2)

    def test_never_follow_artifact_links_or_upload_wrong_file(self):
        key = "macos-arm64"
        file = self.root / self.names[key]
        other = self.root / self.names["source"]
        other.write_bytes(b"dummy")
        for link in [file, self.root / ("puerto-" + key)]:
            link.symlink_to(other)
            with self.assertRaisesRegex(RuntimeError, key):
                publish(self.release, [key], "recover", self.root)
            link.unlink()
        self.assertFalse(self.release.writes)

    def test_dry_run_never_writes(self):
        self.make("windows-x64")
        publish(self.release, ["windows-x64"], "test", self.root)
        self.assertFalse(self.release.writes)

    def test_release_event_then_retry(self):
        outputs = self.root / "outputs"
        env = dict(GITHUB_EVENT_NAME="release", GITHUB_REPOSITORY="example/puerto",
                   EVENT_RELEASE="10", GITHUB_SHA="abc", TAG="v1.2.3",
                   GITHUB_OUTPUT=str(outputs), MODE="recover", TARGET="all")
        with patch.dict(os.environ, env), patch.object(Release, "api", self.release.api):
            main("plan")
            values = dict(line.split("=", 1) for line in outputs.read_text().splitlines())
            rows = json.loads(values["matrix"])["include"]
            self.assertEqual(len(rows), 7)
            arm = json.loads(values["apple"])["include"]
            others = json.loads(values["others"])["include"]
            self.assertEqual([r["id"] for r in arm], ["macos-arm64"])
            self.assertEqual(len(others), 6)
            self.assertCountEqual(rows, arm + others)
            self.assertEqual(values["sha"], env["GITHUB_SHA"])
            self.assertEqual(values["release"], env["EVENT_RELEASE"])
            for row in rows:
                self.make(row["id"])
            os.environ.update(SOURCE_SHA=values["sha"], RELEASE_ID=values["release"],
                              MATRIX=values["matrix"])
            with patch("scripts.release.publish", side_effect=lambda r, keys, mode:
                       publish(r, keys, mode, self.root)):
                main("publish")
                main("publish")
            self.assertEqual(len(self.release.writes), 8)
            self.assertEqual(self.release.writes[-1], SUMS)
            os.environ["GITHUB_SHA"] = "changed"
            with self.assertRaisesRegex(ValueError, "etiqueta"):
                main("plan")

    def test_apple_publish_from_automatic_tag_requires_matching_ref_sha_and_release(self):
        self.make("macos-arm64")
        env = dict(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_REPOSITORY="example/puerto",
                   GITHUB_REF="refs/tags/v1.2.3", TAG="v1.2.3", GITHUB_SHA="abc", SOURCE_SHA="abc",
                   RELEASE_ID="10", MATRIX='{"include":[{"id":"macos-arm64"}]}', MODE="test")
        with patch.dict(os.environ, env), patch.object(Release, "api", self.release.api), \
                patch("scripts.release.publish", side_effect=lambda r, keys, mode:
                      publish(r, keys, mode, self.root)):
            main("publish")
            self.assertFalse(self.release.writes)
            with self.assertRaises(ValueError):
                main("plan")
            for changes in [dict(GITHUB_REF="refs/heads/dev"), dict(GITHUB_REF="refs/tags/v1.2.4"),
                            dict(GITHUB_SHA="changed"), dict(SOURCE_SHA="other"), dict(RELEASE_ID="11")]:
                with patch.dict(os.environ, changes), self.assertRaises(ValueError):
                    main("publish")
            os.environ["MODE"] = "recover"
            main("publish")
            self.assertEqual(self.release.writes, [self.names["macos-arm64"], SUMS])

    def test_changed_tag_or_release(self):
        self.release.commit = "different"
        with self.assertRaisesRegex(ValueError, "etiqueta"):
            self.release.refresh()
        self.release.release_id = "999"
        with self.assertRaisesRegex(ValueError, "release"):
            self.release.refresh()

    def test_never_overwrite_existing_package(self):
        key = "macos-arm64"
        self.make(key)
        self.release.remote[self.names[key]] = b"existing"
        with self.assertRaisesRegex(ValueError, "conservó"):
            self.release.put(self.root / ("puerto-" + key) / self.names[key])
        self.assertFalse(self.release.writes)

    def test_unconfirmed_success_is_not_uploaded_twice(self):
        key = "windows-arm64"
        self.make(key)
        def disconnect(*args):
            self.release.upload(*args)
            raise subprocess.CalledProcessError(1, "gh")
        with patch("scripts.release.gh", disconnect):
            self.release.put(self.root / ("puerto-" + key) / self.names[key])
        self.assertEqual(self.release.writes, [self.names[key]])
