"""Plan builds from one published tag and reconcile its GitHub release assets."""
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

# ID, runner and asset name. No user-provided runner names or paths.
PACKAGES = {
    "macos-arm64": ("macos-26", "Puerto-{}-macOS-arm64.zip"),
    "macos-x86_64": ("macos-15-intel", "Puerto-{}-macOS-x86_64.zip"),
    "windows-x64": ("windows-2025", "Puerto-{}-windows-x64-setup.exe"),
    "windows-arm64": ("windows-11-arm", "Puerto-{}-windows-arm64-setup.exe"),
    "debian-amd64": ("ubuntu-24.04", "puerto_{}_amd64.deb"),
    "debian-arm64": ("ubuntu-24.04-arm", "puerto_{}_arm64.deb"),
    "source": ("ubuntu-24.04", "Puerto-{}-fuente.zip"),
}
SUMS = "SHA256SUMS"
APPLE = "macos-arm64"
CROSS = "macos-arm64-cross"
APPLE_QUEUE_SECONDS = 300


def version(tag):
    n = r"(?:0|[1-9][0-9]*)"
    if not re.fullmatch(rf"v?{n}\.{n}\.{n}(?:-[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*)?", tag):
        raise ValueError("Usa vX.Y.Z o X.Y.Z, opcionalmente con sufijo de prepublicación")
    return tag.removeprefix("v")


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def uploaded(asset):
    return asset and asset["state"] == "uploaded" and asset["size"] > 0


def jobs(names, assets, target, mode):
    # The manual Intel recovery produces the same ARM64 asset, never a new name.
    if target == CROSS:
        target = APPLE
    if target != "all" and target not in names:
        raise ValueError("Destino desconocido")
    if mode not in ("test", "recover"):
        raise ValueError("Modo desconocido")
    matrix = []
    for key, name in names.items():
        if target not in ("all", key) or (mode == "recover" and uploaded(assets.get(name))):
            continue
        system, _, arch = key.partition("-")
        row = dict(id=key, runner=PACKAGES[key][0], os=system, arch=arch)
        if system == "debian":
            row["image"] = "rust:1-bookworm"
        matrix.append(row)
    return matrix


def gh(*args):
    return subprocess.check_output(["gh", *args])


class Release:
    def __init__(self, tag, repo, release_id="", commit=""):
        self.tag, self.repo = tag, repo
        self.names = {k: fmt.format(version(tag)) for k, (_, fmt) in PACKAGES.items()}
        self.release_id, self.commit = release_id, commit
        self.refresh()

    def api(self, path):
        return json.loads(gh("api", f"repos/{self.repo}/{path}"))

    def refresh(self):
        data = self.api(f"releases/tags/{self.tag}")
        if data["tag_name"] != self.tag or data["draft"] or not data["published_at"]:
            raise ValueError("Se requiere un release publicado")
        if self.release_id and str(data["id"]) != self.release_id:
            raise ValueError("Se reemplazó el release durante la ejecución")
        ref = self.api(f"git/ref/tags/{self.tag}")["object"]
        while ref["type"] == "tag":
            ref = self.api("git/tags/" + ref["sha"])["object"]
        if ref["type"] != "commit" or (self.commit and ref["sha"] != self.commit):
            raise ValueError("La etiqueta cambió durante la ejecución")
        self.release_id, self.commit = str(data["id"]), ref["sha"]
        self.assets = {a["name"]: a for a in data["assets"]}

    def put(self, path):
        # A failed request may already have reached GitHub. Check before retrying.
        name, expected = path.name, "sha256:" + sha(path)
        for attempt in range(3):
            self.refresh()
            old = self.assets.get(name)
            if uploaded(old):
                if old.get("digest") == expected:
                    return
                if name != SUMS:
                    raise ValueError(f"Ya existe un archivo distinto. Se conservó {name}")
            elif old:
                if old["state"] != "starter" or old["size"] != 0:
                    raise ValueError(f"Estado inesperado para {name}")
                # Only discard an empty placeholder left by an interrupted upload.
                gh("api", "--method", "DELETE", f"repos/{self.repo}/releases/assets/{old['id']}")
            flags = ["--clobber"] if name == SUMS and uploaded(old) else []
            try:
                gh("release", "upload", self.tag, str(path), "-R", self.repo, *flags)
            except subprocess.CalledProcessError:
                print(f"Intento {attempt+1} de subida fallido para {name}", flush=True)
            self.refresh()
            remote = self.assets.get(name)
            if uploaded(remote) and remote.get("digest") == expected:
                print(f"SHA-256 verificado en GitHub · {name}")
                return
            if attempt < 2:
                time.sleep(2 ** (attempt + 1))
        raise RuntimeError(f"No se pudo confirmar la subida de {name}")

    def checksums(self):
        lines = []
        for name in sorted(self.names.values()):
            asset = self.assets.get(name)
            if not uploaded(asset):
                continue
            digest = asset.get("digest") or ""
            if not re.fullmatch("sha256:[0-9a-f]{64}", digest):
                raise ValueError(f"Falta SHA-256 en GitHub para {name}")
            lines.append(f"{digest[7:]}  {name}\n")
        return "".join(lines)


def artifact_path(root, key, name):
    # download-artifact v8 extracts one matching artifact directly into root.
    # With several matches it uses one directory per artifact instead.
    directory = root / ("puerto-" + key)
    if root.is_symlink() or directory.is_symlink():
        raise ValueError("Directorio de artefactos no permitido")
    if directory.is_dir():
        return directory / name
    return root / name


def publish(release, requested, mode, root=Path("artifacts")):
    # Never execute files from build jobs. Publish only expected basenames.
    failed = []
    for key in requested:
        name = release.names[key]
        try:
            if mode == "recover" and uploaded(release.assets.get(name)):
                print(f"Conservado · {name}")
                continue
            path = artifact_path(root, key, name)
            if not path.is_file() or path.is_symlink() or not path.stat().st_size:
                raise ValueError(f"Falta el artefacto de {key}")
            print(f"{sha(path)}  {name}", flush=True)
            if mode == "recover":
                release.put(path)
        except (ValueError, OSError, RuntimeError, subprocess.CalledProcessError) as error:
            print(f"::error::{error}")
            failed.append(key)

    if mode == "recover":
        release.refresh()
        checks = release.checksums()
        if checks:
            with tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / SUMS
                path.write_text(checks)
                release.put(path)
        pending = [k for k, n in release.names.items() if not uploaded(release.assets.get(n))]
        for key in pending:
            if key in requested and key not in failed:
                failed.append(key)
        status = "Pendientes: " + ", ".join(pending) if pending else "Todos los paquetes disponibles"
    else:
        status = "Simulación sin cambios en el release"
    summary = (f"### Puerto {release.tag}\n\n{status}\n\n"
               f"Commit de origen `{release.commit}`\n\n"
               f"[Ver release](https://github.com/{release.repo}/releases/tag/{release.tag})\n")
    if failed:
        summary += "\nReintenta los jobs fallidos o ejecuta **Publicar Puerto** en main con esta etiqueta y **recover**.\n"
    print(summary)
    if os.getenv("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as output:
            output.write(summary)
    if failed:
        raise RuntimeError("Fallaron " + ", ".join(failed))


def matrix(rows):
    return json.dumps({"include": rows}, separators=(",", ":")) if rows else ""


def watch_apple(env):
    """Request Intel only while the current attempt has no native runner."""
    path = (f"repos/{env['GITHUB_REPOSITORY']}/actions/runs/{env['GITHUB_RUN_ID']}"
            f"/attempts/{env['GITHUB_RUN_ATTEMPT']}/jobs")
    # The monitor can start before GitHub lists its sibling job. A missing record
    # or a transient API error is not evidence that the runner is unavailable.
    while True:
        try:
            records = json.loads(gh("api", path))["jobs"]
        except subprocess.CalledProcessError:
            print("No se pudo consultar la cola. Reintentando…", flush=True)
            time.sleep(10)
            continue
        primary = [j for j in records if j["name"] == f"Compilar {APPLE}"]
        if not primary:
            time.sleep(5)
            continue
        if len(primary) != 1:
            raise RuntimeError("Hay más de un trabajo nativo en el mismo intento")
        job = primary[0]
        # GitHub can populate started_at while the job is still queued.
        if (job.get("runner_id") or job.get("runner_name") or job.get("steps")
                or job["status"] == "in_progress"):
            print(f"GitHub asignó un Mac ARM64 al trabajo {job['id']}.")
            return False
        if job["conclusion"] in ("cancelled", "failure", "timed_out"):
            print(f"::notice::El trabajo {job['id']} terminó sin equipo. Se activará Intel.")
            return True
        if job["status"] == "completed":
            return False
        if job["status"] != "queued":
            time.sleep(5)
            continue
        created = datetime.fromisoformat(job["created_at"].replace("Z", "+00:00"))
        elapsed = time.time() - created.timestamp()
        if elapsed >= APPLE_QUEUE_SECONDS:
            print(f"::notice::ARM64 lleva {elapsed:.0f} s en cola sin equipo. Se activará Intel.")
            return True
        print(f"ARM64 en cola · {elapsed:.0f}/{APPLE_QUEUE_SECONDS} s", flush=True)
        time.sleep(min(15, APPLE_QUEUE_SECONDS - elapsed))


def main(command):
    env = os.environ
    auto = env["GITHUB_EVENT_NAME"] == "release"
    if not auto and env["GITHUB_REF"] != "refs/heads/main":
        raise ValueError("Ejecuta la recuperación desde main")
    if command == "plan":
        release = Release(env["TAG"], env["GITHUB_REPOSITORY"], env.get("EVENT_RELEASE"),
                          env["GITHUB_SHA"] if auto else "")
        rows = jobs(release.names, release.assets, env["TARGET"], env["MODE"])
        apple = [r for r in rows if r["id"] == APPLE]
        others = [r for r in rows if r["id"] != APPLE]
        with open(env["GITHUB_OUTPUT"], "a") as output:
            print(f"sha={release.commit}", file=output)
            print(f"release={release.release_id}", file=output)
            print(f"matrix={matrix(rows)}", file=output)
            print(f"others={matrix(others)}", file=output)
            print(f"apple={matrix(apple)}", file=output)
        print("Compilar", [row["id"] for row in rows], "desde", release.commit)
    elif command == "watch-apple":
        backup = watch_apple(env)
        with open(env["GITHUB_OUTPUT"], "a") as output:
            print(f"backup={str(backup).lower()}", file=output)
    elif command == "publish":
        if not env["RELEASE_ID"] or not env["SOURCE_SHA"]:
            raise ValueError("Faltan los identificadores de la planificación")
        release = Release(env["TAG"], env["GITHUB_REPOSITORY"], env["RELEASE_ID"], env["SOURCE_SHA"])
        rows = json.loads(env["MATRIX"])["include"] if env["MATRIX"] else []
        publish(release, [row["id"] for row in rows], env["MODE"])
    else:
        raise ValueError("Operación desconocida")


if __name__ == "__main__":
    main(sys.argv[1])
