"""Compare the installed executable with the MSVC build including Tauri's NSIS tag."""
import sys
from pathlib import Path


def verify(built, installed):
    # tauri-utils::platform::bundle_type stores this tag in the executable.
    # The CLI can restore the unbundled file after running makensis.
    unbundled = b"__TAURI_BUNDLE_TYPE_VAR_UNK"
    nsis = b"__TAURI_BUNDLE_TYPE_VAR_NSS"
    expected = built.replace(unbundled, nsis, 1)
    if nsis not in installed or installed != expected:
        raise ValueError("Installed executable differs from the NSIS build")
    print(f"Verified {len(installed)} bytes including Tauri's NSIS marker")


if __name__ == "__main__":
    verify(*(Path(p).read_bytes() for p in sys.argv[1:]))
