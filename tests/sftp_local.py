"""Exercise SFTP over a temporary OpenSSH master on loopback."""
import asyncio
import os
from pathlib import Path
import tempfile
import sys

import asyncssh
from ssh_local import listener_port, runner


async def shell(process):
    process.stdout.write("SSH_OK\n")
    await process.stdin.read()
    process.exit(0)


async def verify(binary):
    host = asyncssh.generate_private_key("ssh-ed25519")
    key = asyncssh.generate_private_key("ssh-ed25519")
    with tempfile.TemporaryDirectory(dir="/tmp") as workdir:
        root = Path(workdir)
        storage = root / "remote"
        storage.mkdir()
        identity = root / "client"
        identity.write_bytes(key.export_private_key())
        identity.chmod(0o600)
        authorized = root / "authorized"
        authorized.write_bytes(key.export_public_key())
        known = root / "known_hosts"
        socket = str(root / "master")
        async with asyncssh.listen(
            "127.0.0.1", 0, server_host_keys=[host],
            authorized_client_keys=str(authorized), process_factory=shell,
            sftp_factory=lambda ch: asyncssh.SFTPServer(ch, chroot=str(storage)),
        ) as server:
            port = listener_port(server)
            known.write_bytes(f"[127.0.0.1]:{port} ".encode() + host.export_public_key())
            # This master only carries SFTP channels. The real terminal test
            # starts its own interactive SSH process with a dedicated PTY.
            master = await asyncio.create_subprocess_exec(
                "/usr/bin/ssh", "-F", "/dev/null", "-M", "-S", socket, "-T",
                "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes",
                "-o", "StrictHostKeyChecking=yes", "-o", f"UserKnownHostsFile={known}",
                "-p", str(port), "-i", str(identity), "--", "127.0.0.1",
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            )
            try:
                if b"SSH_OK" not in await asyncio.wait_for(master.stdout.readline(), 10):
                    raise RuntimeError("Falló la sesión local de prueba")
                test = await asyncio.create_subprocess_exec(
                    # Share one SSH master without exhausting its session limit.
                    # The parallel transfer test still opens concurrent channels.
                    binary, "--ignored", "local_ssh_channel", "--nocapture", "--test-threads=1",
                    env=dict(os.environ, PUERTO_SFTP_FIXTURE=socket,
                             PUERTO_TEST_PORT=str(port), PUERTO_TEST_IDENTITY=str(identity),
                             PUERTO_TEST_KNOWN=str(known)),
                )
                try:
                    # The eight integration cases run serially on a shared master.
                    # Keep the individual Rust timeouts and bound the whole suite.
                    limit = 480 if sys.platform == "darwin" else 60
                    return await asyncio.wait_for(test.wait(), limit)
                finally:
                    if test.returncode is None:
                        test.kill()
                        await test.wait()
            finally:
                if master.returncode is None:
                    master.terminate()
                await master.wait()


if __name__ == "__main__":
    raise SystemExit(asyncio.run(verify(runner())))
