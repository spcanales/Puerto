import hashlib
import json
import os
import signal
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts import arm64_build
from scripts.release import PACKAGES, SUMS, Release, jobs, main, publish, version, watch_apple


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


class ArmBuildTests(unittest.TestCase):
    env = dict(GITHUB_REPOSITORY="example/puerto", GITHUB_RUN_ID="42",
               GITHUB_RUN_ATTEMPT="2", TARGET="all")

    def state(self, mode, jobs):
        with patch.dict(os.environ, self.env), patch("scripts.arm64_build.subprocess.check_output") as api:
            api.return_value = json.dumps({"jobs": jobs})
            state = arm64_build.peer_state(mode)
            api.assert_called_once_with(
                ["gh", "api", "repos/example/puerto/actions/runs/42/attempts/2/jobs"], timeout=8)
            return state

    def test_cancel_only_for_successful_peer_with_uploaded_zip(self):
        for mode, name in [("native", "Compilar ARM64 desde Intel (macos-arm64, macos-26, macos, arm64)"),
                           ("cross", "Compilar macos-arm64")]:
            peer = dict(name=name, status="completed", conclusion="success",
                        steps=[dict(name="Guardar paquete macos-arm64", conclusion="success")])
            self.assertEqual(self.state(mode, [peer]), "ready")
            for changes in [dict(status="in_progress"), dict(conclusion="failure"),
                            dict(conclusion="cancelled"), dict(steps=[]),
                            dict(steps=[dict(name="Guardar paquete macos-arm64", conclusion="skipped")]),
                            dict(name="Compilar macos-x86_64")]:
                self.assertNotEqual(self.state(mode, [dict(peer, **changes)]), "ready")
            self.assertEqual(self.state(mode, [peer, peer]), "waiting")
            self.assertEqual(self.state(mode, []), "waiting")

    def test_manual_cross_and_retry_on_api_failure(self):
        with patch.dict(os.environ, self.env), patch("scripts.arm64_build.subprocess.check_output") as api:
            api.side_effect = subprocess.TimeoutExpired("gh", 8)
            self.assertEqual(arm64_build.peer_state("native"), "waiting")
            os.environ["TARGET"] = "macos-arm64-cross"
            self.assertEqual(arm64_build.peer_state("cross"), "alone")
            self.assertEqual(api.call_count, 1)

    def test_late_runner_skips_compiler_and_errors_stay_visible(self):
        with patch.object(arm64_build, "peer_state", return_value="ready"), \
                patch("scripts.arm64_build.subprocess.Popen") as spawn:
            self.assertFalse(arm64_build.build("native", ["unused"]))
            spawn.assert_not_called()
        with patch.object(arm64_build, "peer_state", return_value="alone"):
            self.assertTrue(arm64_build.build("native", ["true"]))
            with self.assertRaises(subprocess.CalledProcessError):
                arm64_build.build("cross", ["false"])

    def test_interrupts_only_own_build_group(self):
        with patch.object(arm64_build, "peer_state", side_effect=["waiting", "ready"]), \
                patch.object(arm64_build.subprocess, "Popen") as spawn, \
                patch.object(arm64_build.os, "killpg") as signal_group, \
                patch.object(arm64_build.time, "sleep"), patch.dict(os.environ, GH_TOKEN="test"):
            child = spawn.return_value
            child.pid = 7
            child.wait.side_effect = [subprocess.TimeoutExpired("cargo", 10), 0]
            child.poll.return_value = None
            self.assertFalse(arm64_build.build("cross", ["cargo"]))
            self.assertTrue(spawn.call_args.kwargs["start_new_session"])
            self.assertNotIn("GH_TOKEN", spawn.call_args.kwargs["env"])
            self.assertEqual([c.args for c in signal_group.call_args_list],
                             [(7, signal.SIGTERM), (7, signal.SIGKILL)])


class AppleQueueTests(unittest.TestCase):
    env = dict(GITHUB_REPOSITORY="example/puerto", GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="2")
    job = dict(id=7, name="Compilar macos-arm64", status="queued", conclusion=None,
               created_at="1970-01-01T00:00:00Z", started_at="1970-01-01T00:00:01Z",
               runner_id=None, runner_name=None, steps=[])

    def watch(self, observations, times):
        with patch("scripts.release.gh") as api, patch("scripts.release.time.sleep") as sleep, \
                patch("scripts.release.time.time", side_effect=times):
            api.side_effect = [json.dumps({"jobs": row}) if isinstance(row, list) else row
                               for row in observations]
            result = watch_apple(self.env)
            for request in api.call_args_list:
                self.assertEqual(request.args, ("api", "repos/example/puerto/actions/runs/123/attempts/2/jobs"))
            return result, [c.args[0] for c in sleep.call_args_list]

    def test_wait_from_job_creation_and_recheck_at_five_minutes(self):
        self.assertEqual(self.watch([[self.job]] * 3, [284, 299, 300]), (True, [15, 1]))
        self.assertEqual(self.watch([[self.job]], [344]), (True, []))

    def test_assignment_at_deadline_and_long_build_do_not_trigger_backup(self):
        for change in [dict(runner_id=10), dict(runner_name="GitHub Actions"),
                       dict(steps=[{"conclusion": "failure"}], status="completed", conclusion="failure"),
                       dict(status="in_progress"), dict(status="completed", conclusion="success")]:
            assigned = dict(self.job, **change)
            self.assertEqual(self.watch([[self.job], [assigned]], [299, 300]), (False, [1]))
            self.assertEqual(self.watch([[assigned]], [901]), (False, []))

    def test_unscheduled_job_can_fail_before_timeout(self):
        for reason in ["cancelled", "failure", "timed_out"]:
            job = dict(self.job, status="completed", conclusion=reason)
            self.assertEqual(self.watch([[job]], [20]), (True, []))

    def test_missing_job_and_api_errors_are_not_queue_timeouts(self):
        rows = [[dict(self.job, name="Compilar macos-x86_64")],
                subprocess.CalledProcessError(1, "gh"), [dict(self.job, runner_id=8)]]
        self.assertEqual(self.watch(rows, [344]), (False, [5, 10]))
        with self.assertRaises(RuntimeError):
            self.watch([[self.job, self.job]], [344])

    def test_github_output(self):
        with TemporaryDirectory() as temp:
            output = Path(temp) / "outputs"
            env = dict(self.env, GITHUB_EVENT_NAME="release", GITHUB_OUTPUT=str(output))
            with patch.dict(os.environ, env), patch("scripts.release.watch_apple", side_effect=[True, False]):
                main("watch-apple")
                main("watch-apple")
            self.assertEqual(output.read_text().splitlines(), ["backup=true", "backup=false"])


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
