import hashlib
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts.release import PACKAGES, SUMS, Release, jobs, main, publish, verify_fallback, version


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

    def test_fallback_requires_an_unassigned_runner_in_this_attempt(self):
        env = dict(GITHUB_REPOSITORY="example/puerto", GITHUB_RUN_ID="123", GITHUB_RUN_ATTEMPT="2")
        job = dict(id=7, name="Compilar macos-arm64", conclusion="cancelled",
                   runner_id=0, runner_name="", steps=[])
        with patch("scripts.release.gh") as api:
            api.return_value = json.dumps({"jobs": [job]})
            verify_fallback(env)
            api.assert_called_once_with("api", "repos/example/puerto/actions/runs/123/attempts/2/jobs")
            for change in [dict(runner_id=10), dict(runner_name="GitHub Actions"),
                           dict(steps=[{"conclusion": "failure"}], conclusion="failure"),
                           dict(conclusion="success"), dict(conclusion=None), dict(name="otro")]:
                api.return_value = json.dumps({"jobs": [dict(job, **change)]})
                with self.assertRaises(RuntimeError):
                    verify_fallback(env)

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
        import subprocess
        key = "windows-arm64"
        self.make(key)
        def disconnect(*args):
            self.release.upload(*args)
            raise subprocess.CalledProcessError(1, "gh")
        with patch("scripts.release.gh", disconnect):
            self.release.put(self.root / ("puerto-" + key) / self.names[key])
        self.assertEqual(self.release.writes, [self.names[key]])
