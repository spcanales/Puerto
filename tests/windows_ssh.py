"""Check the Windows SSH client against an ephemeral loopback server."""
import asyncio
import os
import tempfile
from pathlib import Path

import asyncssh
from ssh_local import Fixture, listener_port, runner


async def shell(process):
    process.stdout.write("SSH_OK\n")
    await process.stdin.read()
    process.exit(0)


async def verify():
    binary = runner()
    key = asyncssh.generate_private_key("ssh-ed25519")
    with tempfile.TemporaryDirectory() as directory:
        async with asyncssh.listen(
            "127.0.0.1", 0, server_factory=Fixture, server_host_keys=[key],
            process_factory=shell, kbdint_auth=False,
            sftp_factory=lambda ch: asyncssh.SFTPServer(ch, chroot=str(Path(directory))),
        ) as server:
            test = await asyncio.create_subprocess_exec(
                binary, "--ignored", "windows_ssh_sftp", "--nocapture",
                env=dict(os.environ, PUERTO_TEST_PORT=str(listener_port(server)),
                         PUERTO_TEST_PIN=key.get_fingerprint("sha256")),
            )
            try:
                return await asyncio.wait_for(test.wait(), 90)
            finally:
                if test.returncode is None:
                    test.kill()
                await test.wait()


if __name__ == "__main__":
    raise SystemExit(asyncio.run(verify()))
