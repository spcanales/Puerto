"""Short-lived ARM64 actions. GitHub handles the timer and job dependencies."""
from datetime import datetime
import json
import os
import sys
import subprocess
import time

WORKFLOW = "arm64.yml"
ARTIFACTS = {"native": "puerto-macos-arm64", "cross": "puerto-macos-arm64-cross"}
QUEUE_SECONDS = 300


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


def dispatch(mode, parent, native=""):
    env = os.environ
    data = api(f"workflows/{WORKFLOW}/dispatches", {
        "ref": env["GITHUB_REF_NAME"],
        "inputs": {"parent": parent, "mode": mode, "tag": env["TAG"],
                   "source": env["SOURCE_SHA"], "release": env["RELEASE_ID"],
                   "operation": env["MODE"], "native": native},
    })
    run = data["workflow_run_id"]
    if type(run) is not int or run <= 0 or str(run) == env["GITHUB_RUN_ID"]:
        raise ValueError("Identificador de ejecución ARM64 inválido")
    with open(env["GITHUB_OUTPUT"], "a") as output:
        print(f"run={run}", file=output)
    link = f"[Apple Silicon · {mode}]({data['html_url']})"
    print(link)
    with open(env["GITHUB_STEP_SUMMARY"], "a") as summary:
        print(link, file=summary)


def build_job(run, mode):
    jobs = api(f"runs/{run}/attempts/1/jobs")["jobs"]
    matches = [job for job in jobs if job["name"] == f"Compilar ARM64 ({mode})"]
    if len(matches) != 1:
        raise ValueError(f"No se pudo identificar la compilación ARM64 {mode} de {run}")
    return matches[0]


def backup():
    env = os.environ
    if env["MAC_MODE"] != "native" or env["GITHUB_RUN_ATTEMPT"] != "1":
        raise ValueError("Para recuperar ARM64, usa Publicar Puerto desde main")
    run = env["GITHUB_RUN_ID"]
    job = build_job(run, "native")
    if needs_backup(job, time.time()):
        print("Sin Mac asignado. Se activa el respaldo Intel.")
        dispatch("cross", env["PARENT"], run)
    elif job["status"] == "queued" and not (job.get("runner_id") or job.get("runner_name") or job.get("steps")):
        # An environment created implicitly in a fork has no wait timer.
        raise RuntimeError("Configura la espera de 5 minutos en el entorno puerto-arm64-5min")
    else:
        print("El trabajo nativo ya recibió un equipo o terminó. Se omite Intel.")


def verify_artifact(run, mode):
    for attempt in range(3):
        items = api(f"runs/{run}/artifacts")["artifacts"]
        files = [item for item in items if item["name"] == ARTIFACTS[mode]
                 and not item["expired"] and item["size_in_bytes"] > 0]
        if len(files) == 1:
            return
        if attempt < 2:
            time.sleep(2 ** attempt)
    raise ValueError("No se pudo confirmar el ZIP de Apple Silicon")


def cancel_peer():
    env = os.environ
    mode = env["MAC_MODE"]
    peer = "cross" if mode == "native" else "native"
    run = int(env["PEER"])
    if run <= 0 or str(run) in (env["GITHUB_RUN_ID"], env["PARENT"].split("-")[0]):
        raise ValueError("Identificador de la otra compilación inválido")
    verify_artifact(env["GITHUB_RUN_ID"], mode)
    expected = dict(id=run, run_attempt=1, path=f".github/workflows/{WORKFLOW}",
                    event="workflow_dispatch", head_sha=env["GITHUB_SHA"],
                    display_title=f"ARM64 · {peer} · {env['TAG']} · {env['PARENT']}")
    for attempt in range(3):
        state = api(f"runs/{run}")
        mismatch = [k for k, v in expected.items() if state.get(k) != v]
        if mismatch == ["display_title"] and attempt < 2:
            # GitHub evaluates run-name shortly after the dispatch.
            time.sleep(2 ** attempt)
            continue
        if mismatch:
            raise ValueError(f"Ejecución ARM64 {run} no verificada ({', '.join(mismatch)})")
        # If both uploads succeeded, neither publisher should cancel the other.
        # The release concurrency group serializes idempotent publication.
        if state["status"] == "completed" or build_job(run, peer)["status"] == "completed":
            print("El otro Mac ya terminó.")
            return
        try:
            api(f"runs/{run}/cancel", {})
            print(f"::notice::Cancelación solicitada para ARM64 {peer} · {run}")
            return
        except subprocess.SubprocessError:
            if attempt == 2:
                raise
            time.sleep(2 ** attempt)


def main(command):
    env = os.environ
    if command == "start":
        mode = "cross" if env["TARGET"] == "macos-arm64-cross" else "native"
        dispatch(mode, f"{env['GITHUB_RUN_ID']}-{env['GITHUB_RUN_ATTEMPT']}")
    elif command == "backup":
        backup()
    elif command == "cancel":
        cancel_peer()
    else:
        raise ValueError("Operación desconocida")


if __name__ == "__main__":
    main(sys.argv[1])
