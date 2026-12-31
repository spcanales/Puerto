"""Check the Windows SSH client against an ephemeral loopback server."""
import asyncio
import os
import subprocess
import sys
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
            result = await asyncio.to_thread(
                subprocess.run, [binary, "--ignored", "windows_ssh_sftp", "--nocapture"],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90,
                env=dict(os.environ, PUERTO_TEST_PORT=str(listener_port(server)),
                         PUERTO_TEST_PIN=key.get_fingerprint("sha256")),
            )
            sys.stdout.buffer.write(result.stdout)
            if result.returncode or b"test result: ok. 1 passed" not in result.stdout:
                raise RuntimeError("SSH/SFTP integration test did not pass")


if __name__ == "__main__":
    # The deliberately rejected host key resets its connection. Use the socket
    # selector so closing that connection does not trigger a Proactor callback.
    with asyncio.Runner(loop_factory=asyncio.SelectorEventLoop) as loop:
        loop.run(verify())
