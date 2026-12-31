#!/usr/bin/env bash
# Native build on GitHub-hosted macOS, including the Intel runner.
set -euo pipefail
arch=${1:?expected architecture}
test "$(uname -m)" = "$arch"
export MACOSX_DEPLOYMENT_TARGET=12.0 VITE_PUERTO_ARCH="$arch"
export RUSTUP_TOOLCHAIN=stable CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=false
rustup toolchain install stable --profile minimal --no-self-update
tmp=$(mktemp -d)
python3 -m venv "$tmp/venv"
py="$tmp/venv/bin/python3"
"$py" -m pip install --disable-pip-version-check asyncssh
npm ci --no-audit --no-fund
node --test src/*.test.js
npm run tauri -- build --bundles app --no-sign -- --locked
app=src-tauri/target/release/bundle/macos/Puerto.app
codesign --force --sign - "$app"
cargo test --manifest-path src-tauri/Cargo.toml --locked --release --features custom-protocol -- --test-threads=1
"$py" tests/ssh_local.py
# Use the current test harness even when recovering an older tag. The
# compiled application, test binary and SSH fixture all come from that tag.
cp "$(dirname "$0")/../tests/sftp_local.py" "$tmp/sftp_local.py"
PYTHONPATH="$PWD/tests" "$py" "$tmp/sftp_local.py"
version=$(node -p 'require("./package.json").version')
mkdir -p packages
archive="packages/Puerto-$version-macOS-$arch.zip"
ditto -c -k --norsrc --keepParent "$app" "$archive"
ditto -x -k "$archive" "$tmp/unpacked"
extracted="$tmp/unpacked/Puerto.app"
codesign --verify --deep --strict "$extracted"
info="$extracted/Contents/Info.plist"
test "$(plutil -extract CFBundleShortVersionString raw "$info")" = "$version"
test "$(lipo -archs "$extracted/Contents/MacOS/puerto")" = "$arch"
cmp "$app/Contents/MacOS/puerto" "$extracted/Contents/MacOS/puerto"
cmp licenses/Electerm.txt "$extracted/Contents/Resources/licenses/Electerm.txt"
shasum -a 256 "$archive"
