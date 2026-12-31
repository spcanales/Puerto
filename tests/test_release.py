import hashlib
import json
import os
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts import arm64_runs as arm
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
    job = dict(status="queued", conclusion=None, runner_id=None, runner_name=None, steps=[],
               created_at="1970-01-01T00:00:00Z", started_at="1970-01-01T00:00:01Z")

    def setUp(self):
        env = patch.dict(os.environ, GITHUB_REPOSITORY="example/puerto", GITHUB_RUN_ID="123",
                         GITHUB_RUN_ATTEMPT="2", GITHUB_REF_NAME="main", GITHUB_SHA="abc",
                         TAG="v1.2.3", SOURCE_SHA="def", TARGET="all")
        env.start()
        self.addCleanup(env.stop)
        sleep = patch.object(arm.time, "sleep")
        self.sleep = sleep.start()
        self.addCleanup(sleep.stop)
        self.build = arm.AppleBuild()

    def test_backup_after_five_minutes_without_assignment_only(self):
        self.assertFalse(arm.needs_backup(self.job, 299))
        self.assertTrue(arm.needs_backup(self.job, 300))
        for change in [dict(runner_id=7), dict(runner_name="Mac"), dict(steps=[{}]),
                       dict(status="in_progress"), dict(status="completed", conclusion="success")]:
            self.assertFalse(arm.needs_backup(dict(self.job, **change), 310))
        for reason in ("cancelled", "failure", "timed_out"):
            failed = dict(self.job, status="completed", conclusion=reason)
            self.assertTrue(arm.needs_backup(failed, 15))
            self.assertFalse(arm.needs_backup(dict(failed, runner_id=7), 500))

    def state(self, mode, status="queued", conclusion=None):
        return dict(id=11 if mode == "native" else 22, run_attempt=1, head_sha="abc",
                    status=status, conclusion=conclusion, event="workflow_dispatch",
                    path=".github/workflows/arm64.yml", display_title=f"ARM64 · {mode} · v1.2.3 · 123-2")

    @staticmethod
    def artifact(mode, **changes):
        item = dict(name=arm.ARTIFACTS[mode], expired=False, size_in_bytes=7)
        return {"artifacts": [dict(item, **changes)]}

    def race(self, winner, status):
        native = self.state("native")
        cross = self.state("cross", status)
        complete = self.state(winner, "completed", "success")
        loser = native if winner == "cross" else cross
        answers = [{"workflow_run_id": 11, "html_url": "native"}, native,
                   {"jobs": [self.job]}, {"workflow_run_id": 22, "html_url": "cross"}]
        if winner == "cross":
            answers.extend([native, cross, native])
        answers.extend([complete, self.artifact(winner), loser])
        if status != "completed":
            answers.append({})
        with patch.object(arm, "api", side_effect=answers) as api:
            self.assertEqual(self.build.coordinate(), (complete["id"], arm.ARTIFACTS[winner]))
            return [c.args for c in api.call_args_list if len(c.args) == 2]

    def test_cross_cancels_queued_native_without_runner(self):
        calls = self.race("cross", "queued")
        self.assertEqual(calls[-1], ("runs/11/cancel", {}))
        self.assertEqual([c[1]["inputs"]["mode"] for c in calls[:-1]], ["native", "cross"])

    def test_native_cancels_queued_or_running_backup(self):
        for status in ("queued", "in_progress", "completed"):
            self.build = arm.AppleBuild()
            calls = self.race("native", status)
            cancellations = [c for c in calls if c[0].endswith("/cancel")]
            self.assertEqual(cancellations, [] if status == "completed" else [("runs/22/cancel", {})])

    def test_missing_or_invalid_artifact_does_not_cancel_other_run(self):
        for change in (dict(expired=True), dict(name="other"), dict(size_in_bytes=0)):
            answers = [{"workflow_run_id": 11, "html_url": "native"}, self.state("native"),
                       {"jobs": [self.job]}, {"workflow_run_id": 22, "html_url": "cross"},
                       self.state("native", "completed", "success"), *[self.artifact("native", **change)] * 3,
                       self.state("cross", "completed", "success"), self.artifact("cross")]
            with patch.object(arm, "api", side_effect=answers) as api:
                self.assertEqual(arm.AppleBuild().coordinate(), (22, "puerto-macos-arm64-cross"))
                self.assertFalse(any(c.args[0].endswith("/cancel") for c in api.call_args_list))

    def test_manual_cross_dispatch_checks_attempt_and_source(self):
        answers = [{"workflow_run_id": 22, "html_url": "cross"}, self.state("cross", "completed", "success"),
                   {"artifacts": []}, self.artifact("cross")]
        with patch.object(arm, "api", side_effect=answers) as api:
            self.assertEqual(self.build.coordinate(True), (22, "puerto-macos-arm64-cross"))
            self.assertEqual(api.call_args_list[0].args, ("workflows/arm64.yml/dispatches",
                             dict(ref="main", inputs=dict(parent="123-2", mode="cross",
                                                         tag="v1.2.3", source="def"))))
            self.assertEqual(api.call_count, 4)

    def test_release_dispatch_uses_the_tag_and_reports_only_the_winner(self):
        answers = [{"workflow_run_id": 11, "html_url": "native"},
                   self.state("native", "completed", "success"), self.artifact("native")]
        with TemporaryDirectory() as temp, patch.object(arm, "api", side_effect=answers) as api, \
                patch.object(arm.signal, "signal"):
            output = Path(temp) / "outputs"
            with patch.dict(os.environ, GITHUB_OUTPUT=str(output), GITHUB_REF_NAME="v1.2.3",
                            SOURCE_SHA="abc"):
                arm.main()
            self.assertEqual(api.call_args_list[0].args[1]["ref"], "v1.2.3")
            self.assertEqual(output.read_text().splitlines(), ["run=11", "artifact=puerto-macos-arm64"])

    def test_failed_worker_cannot_cancel_an_active_build(self):
        answers = [{"workflow_run_id": 11, "html_url": "native"}, self.state("native"),
                   {"jobs": [self.job]}, {"workflow_run_id": 22, "html_url": "cross"},
                   self.state("native", "completed", "failure"), self.state("cross", "in_progress"),
                   self.state("cross", "completed", "success"), self.artifact("cross")]
        with patch.object(arm, "api", side_effect=answers) as api:
            self.assertEqual(self.build.coordinate(), (22, "puerto-macos-arm64-cross"))
            self.assertFalse(any(c.args[0].endswith("/cancel") for c in api.call_args_list))

    def test_interrupted_coordinator_cleans_up_both_workers(self):
        answers = [{"workflow_run_id": 11, "html_url": "native"}, self.state("native"),
                   {"jobs": [self.job]}, {"workflow_run_id": 22, "html_url": "cross"},
                   KeyboardInterrupt(), self.state("native"), {}, self.state("cross"), {}]
        with patch.object(arm, "api", side_effect=answers) as api, patch.object(arm.signal, "signal"):
            with self.assertRaises(KeyboardInterrupt):
                arm.main()
            self.assertEqual([c.args for c in api.call_args_list if c.args[0].endswith("/cancel")],
                             [("runs/11/cancel", {}), ("runs/22/cancel", {})])

    def test_wait_for_run_name_but_never_cancel_foreign_run_or_rerun(self):
        self.build.runs["native"] = 11
        state = self.state("native")
        with patch.object(arm, "api", side_effect=[dict(state, display_title="Puerto"), state, {}]) as api:
            self.build.cancel("native")
            api.assert_called_with("runs/11/cancel", {})
            self.sleep.assert_called_once_with(2)
        for change in (dict(id=99), dict(run_attempt=2), dict(path="release.yml"),
                       dict(event="push"), dict(head_sha="other"), dict(display_title="another")):
            with patch.object(arm, "api", return_value=dict(state, **change)) as api:
                with self.assertRaises(ValueError):
                    self.build.cancel("native")
                self.assertTrue(all(c.args == ("runs/11",) for c in api.call_args_list))

    def test_parent_and_duplicate_run_ids_rejected(self):
        self.build.runs["native"] = 11
        for run in (123, 11, 0, None):
            with patch.object(arm, "api", return_value={"workflow_run_id": run}):
                with self.assertRaises(ValueError):
                    self.build.start("cross")
        self.assertEqual(self.build.runs, {"native": 11})

    def test_retry_get_but_never_duplicate_a_dispatch(self):
        failure = subprocess.TimeoutExpired("gh", 20)
        with patch.object(arm.subprocess, "check_output", side_effect=[failure, b"{}", failure]) as gh:
            self.assertEqual(arm.api("runs/11"), {})
            with self.assertRaises(subprocess.TimeoutExpired):
                self.build.start("native")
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
