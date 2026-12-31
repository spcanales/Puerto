"""Coordinate isolated ARM64 runs so a queued Mac can be cancelled by run ID."""
from datetime import datetime
import json
import os
import signal
import subprocess
import time

WORKFLOW = "arm64.yml"
ARTIFACTS = {"native": "puerto-macos-arm64", "cross": "puerto-macos-arm64-cross"}
QUEUE_SECONDS = 300
POLL_SECONDS = 10


def api(path, body=None):
    repo = os.environ["GITHUB_REPOSITORY"]
    args = ["gh", "api", "-H", "X-GitHub-Api-Version: 2026-03-10",
            f"repos/{repo}/actions/{path}"]
    if body is not None:
        args += ["--method", "POST", "--input", "-"]
    # A dispatch must never be blindly retried: it could start a second Mac.
    for attempt in range(3):
        try:
            raw = subprocess.check_output(args, timeout=20,
                                          input=json.dumps(body).encode() if body is not None else None)
            return json.loads(raw) if raw.strip() else {}
        except (subprocess.SubprocessError, ValueError):
            if body is not None or attempt == 2:
                raise
            time.sleep(2 ** attempt)


def needs_backup(job, now):
    # GitHub sometimes sets started_at before actually allocating a runner.
    if job.get("runner_id") or job.get("runner_name") or job.get("steps"):
        return False
    if job["status"] == "completed":
        return job["conclusion"] in ("cancelled", "failure", "timed_out")
    if job["status"] != "queued":
        return False
    created = datetime.fromisoformat(job["created_at"].replace("Z", "+00:00"))
    return now - created.timestamp() >= QUEUE_SECONDS


class AppleBuild:
    def __init__(self):
        self.parent = f"{os.environ['GITHUB_RUN_ID']}-{os.environ['GITHUB_RUN_ATTEMPT']}"
        self.tag = os.environ["TAG"]
        self.runs = {}

    def start(self, mode):
        if mode not in ARTIFACTS or mode in self.runs:
            raise ValueError("Compilación ARM64 duplicada o desconocida")
        data = api(f"workflows/{WORKFLOW}/dispatches", {
            "ref": os.environ["GITHUB_REF_NAME"],
            "inputs": {"parent": self.parent, "mode": mode, "tag": self.tag,
                       "source": os.environ["SOURCE_SHA"]},
        })
        run = data["workflow_run_id"]
        if (type(run) is not int or run <= 0 or str(run) == os.environ["GITHUB_RUN_ID"]
                or run in self.runs.values()):
            raise ValueError("Identificador de ejecución ARM64 inválido")
        self.runs[mode] = run
        print(f"ARM64 {mode} · {data['html_url']}", flush=True)

    def inspect(self, mode):
        # Only trust the exact dispatch this parent attempt created. Never
        # search by tag or cancel a later manual rerun of a previous worker.
        run = self.runs[mode]
        expected = dict(id=run, run_attempt=1, path=f".github/workflows/{WORKFLOW}",
                        event="workflow_dispatch", head_sha=os.environ["GITHUB_SHA"],
                        display_title=f"ARM64 · {mode} · {self.tag} · {self.parent}")
        # The dispatch can return before GitHub has evaluated run-name.
        for delay in (0, 2, 4, 8, 12):
            if delay:
                time.sleep(delay)
            data = api(f"runs/{run}")
            mismatch = [key for key, value in expected.items() if data.get(key) != value]
            if not mismatch:
                return data
            if mismatch != ["display_title"]:
                break
        raise ValueError(f"Ejecución ARM64 {run} no verificada ({', '.join(mismatch)})")

    def cancel(self, mode):
        run = self.runs[mode]
        for attempt in range(3):
            data = self.inspect(mode)
            if data["status"] == "completed":
                return
            try:
                api(f"runs/{run}/cancel", {})
                print(f"::notice::Cancelación solicitada para ARM64 {mode} · {run} · {data['status']}")
                return
            except subprocess.SubprocessError:
                # It may have completed between GET and POST.
                time.sleep(2 ** attempt)
        if self.inspect(mode)["status"] != "completed":
            raise RuntimeError(f"GitHub no aceptó la cancelación de {run}")

    def usable(self, mode):
        run = self.runs[mode]
        for delay in (0, 2, 4):
            if delay:
                time.sleep(delay)
            items = api(f"runs/{run}/artifacts")["artifacts"]
            files = [item for item in items if item["name"] == ARTIFACTS[mode]
                     and not item["expired"] and item["size_in_bytes"] > 0]
            if len(files) == 1:
                return True
        return False

    def coordinate(self, cross_only=False):
        self.start("cross" if cross_only else "native")
        finished = set()
        assigned = False
        while True:
            for mode in list(self.runs):
                if mode in finished:
                    continue
                run = self.runs[mode]
                state = self.inspect(mode)
                done = state["status"] == "completed"
                if done and state["conclusion"] == "success" and self.usable(mode):
                    for other in self.runs:
                        if other != mode and other not in finished:
                            try:
                                self.cancel(other)
                            except (ValueError, RuntimeError, subprocess.SubprocessError) as error:
                                print(f"::warning::No se pudo cancelar el otro Mac: {error}")
                    return run, ARTIFACTS[mode]
                if mode == "native" and "cross" not in self.runs and not assigned:
                    jobs = api(f"runs/{run}/attempts/1/jobs")["jobs"]
                    if len(jobs) == 1:
                        job = jobs[0]
                        if needs_backup(job, time.time()):
                            self.start("cross")
                        assigned = bool(job.get("runner_id") or job["status"] == "in_progress")
                if done:
                    print(f"::warning::ARM64 {mode} terminó sin ZIP válido · {run}")
                    finished.add(mode)
            if finished == self.runs.keys():
                raise RuntimeError("Ninguna compilación ARM64 entregó un ZIP válido")
            time.sleep(POLL_SECONDS)


def interrupted(signum, _frame):
    raise SystemExit(128 + signum)


def main():
    build = AppleBuild()
    signal.signal(signal.SIGTERM, interrupted)
    try:
        run, artifact = build.coordinate(os.environ["TARGET"] == "macos-arm64-cross")
    except (KeyboardInterrupt, SystemExit, Exception):
        for mode in build.runs:
            try:
                build.cancel(mode)
            except (ValueError, RuntimeError, subprocess.SubprocessError) as error:
                print(f"::warning::{error}")
        raise
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print(f"run={run}", file=output)
        print(f"artifact={artifact}", file=output)
    print(f"ZIP ARM64 confirmado · {artifact} · {run}")


if __name__ == "__main__":
    main()
