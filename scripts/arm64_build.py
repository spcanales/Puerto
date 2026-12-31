"""Stop the redundant macOS ARM64 compiler once its peer has a usable ZIP."""
import json
import os
import signal
import subprocess
import sys
import time

POLL_SECONDS = 10
NATIVE = "Compilar macos-arm64"
BACKUP = "Compilar ARM64 desde Intel"
UPLOAD = "Guardar paquete macos-arm64"


def peer_state(mode):
    if mode == "cross" and os.environ.get("TARGET") == "macos-arm64-cross":
        return "alone"
    env = os.environ
    path = (f"repos/{env['GITHUB_REPOSITORY']}/actions/runs/{env['GITHUB_RUN_ID']}"
            f"/attempts/{env['GITHUB_RUN_ATTEMPT']}/jobs")
    try:
        data = subprocess.check_output(["gh", "api", path], timeout=8)
        jobs = json.loads(data)["jobs"]
    except (OSError, subprocess.SubprocessError, ValueError, KeyError):
        print("::warning::No se pudo consultar el otro Mac. Continúa la compilación.", flush=True)
        return "waiting"

    # GitHub may append a matrix description in parentheses.
    peer = BACKUP if mode == "native" else NATIVE
    matches = [job for job in jobs if job["name"].split(" (", 1)[0] == peer]
    if len(matches) != 1 or matches[0]["status"] != "completed":
        return "waiting"
    job = matches[0]
    if job["conclusion"] == "success" and any(
        step["name"] == UPLOAD and step["conclusion"] == "success"
        for step in job.get("steps") or []
    ):
        return "ready"
    return "alone"


def stop_group(process):
    # The shell can exit before cargo, rustc or a test server. Signal the whole
    # private group and keep the leader unreaped until escalation is complete.
    try:
        os.killpg(process.pid, signal.SIGTERM)
        time.sleep(2)
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()


def terminate(signum, _frame):
    # Let the supervisor clean up its private session on an external cancellation.
    raise SystemExit(128 + signum)


def build(mode, command):
    state = peer_state(mode)
    if state == "ready":
        return False
    child_env = os.environ.copy()
    child_env.pop("GH_TOKEN", None)
    proc = subprocess.Popen(command, env=child_env, start_new_session=True)
    try:
        while True:
            try:
                code = proc.wait(timeout=POLL_SECONDS if state == "waiting" else None)
            except subprocess.TimeoutExpired:
                state = peer_state(mode)
                if state == "ready" and proc.poll() is None:
                    return False
                continue
            if code:
                raise subprocess.CalledProcessError(code, command)
            return state == "alone" or peer_state(mode) != "ready"
    finally:
        if proc.poll() is None:
            stop_group(proc)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    mode = sys.argv[1]
    if mode not in ("native", "cross"):
        raise ValueError("Modo ARM64 desconocido")
    if not build(mode, ["bash", "../scripts/macos-ci.sh", "arm64", mode]):
        print("::notice::El otro Mac ya validó y subió el ZIP ARM64. Se cancela la compilación redundante.")
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print("redundant=true", file=output)
