#!/usr/bin/env bash
# Test natively on the assigned Mac before packaging the requested architecture.
set -euo pipefail
arch=${1:?expected architecture}
mode=${2:-native}
host=$(uname -m)
case "$mode:$host:$arch" in
  native:arm64:arm64|native:x86_64:x86_64|cross:x86_64:arm64) ;;
  *) echo "Combinación de compilación no válida ($mode, $host, $arch)" >&2; exit 1 ;;
esac
export MACOSX_DEPLOYMENT_TARGET=12.0 VITE_PUERTO_ARCH="$arch"
export RUSTUP_TOOLCHAIN=stable CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=false
rustup toolchain install stable --profile minimal --no-self-update
tmp=$(mktemp -d)
echo "Puerto macOS · modo $mode · equipo $host · destino $arch"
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
if [[ "$mode" == cross ]]; then
  # An Intel host cannot execute ARM64. Build the complete Tauri bundle for
  # Apple Silicon, not a renamed Intel app. The tests above used the host.
  target=aarch64-apple-darwin
  rustup target add "$target"
  npm run tauri -- build --target "$target" --bundles app --no-sign -- --locked
  app="src-tauri/target/$target/release/bundle/macos/Puerto.app"
  codesign --force --sign - "$app"
  echo "::notice::ARM64 compilado en Intel. Las pruebas de ejecución se realizaron en Intel."
fi
version=$(node -p 'require("./package.json").version')
mkdir -p packages
archive="packages/Puerto-$version-macOS-$arch.zip"
ditto -c -k --norsrc --keepParent "$app" "$archive"
ditto -x -k "$archive" "$tmp/unpacked"
extracted="$tmp/unpacked/Puerto.app"
codesign --verify --deep --strict "$extracted"
info="$extracted/Contents/Info.plist"
test "$(plutil -extract CFBundleIdentifier raw "$info")" = cl.puerto.terminal
test "$(plutil -extract CFBundleShortVersionString raw "$info")" = "$version"
test "$(lipo -archs "$extracted/Contents/MacOS/puerto")" = "$arch"
cmp "$app/Contents/MacOS/puerto" "$extracted/Contents/MacOS/puerto"
cmp licenses/Electerm.txt "$extracted/Contents/Resources/licenses/Electerm.txt"
shasum -a 256 "$archive"
