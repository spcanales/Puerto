"""Run with Python 3 and AsyncSSH, after building the release binary."""
import asyncio
import json
import os
from pathlib import Path
import subprocess
import tempfile
import sys
import asyncssh

ROOT = Path(__file__).resolve().parents[1]


class Fixture(asyncssh.SSHServer):
    def password_auth_supported(self):
        return True

    def validate_password(self, username, password):
        return username == "puerto-test" and password == "prueba-ñ ! 27"


async def shell(process):
    process.stdout.write("AUTENTICACION_OK\n")
    await asyncio.sleep(0.3)
    process.exit(0)


def listener_port(server):
    # AsyncSSH on Debian 12 exposes the underlying asyncio.Server sockets.
    if hasattr(server, "get_port"):
        return server.get_port()
    return server.sockets[0].getsockname()[1]


def runner():
    output = subprocess.check_output(
        ["cargo", "test", "--locked", "--release", "--features", "custom-protocol",
         "--no-run", "--message-format=json"],
        cwd=ROOT / "src-tauri",
        text=True,
    )
    return next(
        row["executable"]
        for row in map(json.loads, output.splitlines())
        if row.get("executable") and row["profile"]["test"]
    )


async def verify():
    binary = ROOT / "src-tauri/target/release/bundle/macos/Puerto.app/Contents/MacOS/puerto"
    if sys.platform == "linux":
        binary = ROOT / "src-tauri/target/release/puerto"
    if not binary.is_file():
        raise SystemExit("Compila primero Puerto")
    test_path = runner()
    host = asyncssh.generate_private_key("ssh-ed25519")
    with tempfile.TemporaryDirectory() as workdir:
        known = Path(workdir) / "known_hosts"
        async with asyncssh.listen(
            "127.0.0.1", 0, server_factory=Fixture, server_host_keys=[host],
            process_factory=shell, kbdint_auth=False
        ) as server:
            port = listener_port(server)
            known.write_bytes(f"[127.0.0.1]:{port} ".encode() + host.export_public_key())
            env = dict(os.environ, PUERTO_TEST_HOSTS=str(known),
                       PUERTO_TEST_BIN=str(binary), PUERTO_TEST_PORT=str(port))
            test = await asyncio.create_subprocess_exec(
                test_path, "--ignored", "password_ssh_local", "--nocapture", env=env
            )
            try:
                return await asyncio.wait_for(test.wait(), 60)
            finally:
                if test.returncode is None:
                    test.kill()
                    await test.wait()


if __name__ == "__main__":
    raise SystemExit(asyncio.run(verify()))
