#!/usr/bin/env bash
# Run inside the disposable Debian 12 build container in debian.yml.
set -euo pipefail
arch=$(dpkg --print-architecture)
test "$arch" = "${1:?expected architecture}"
export DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8
export PATH="/usr/local/cargo/bin:$PATH"
apt-get update -q
apt-get install -y --no-install-recommends build-essential pkg-config libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev librsvg2-dev libssl-dev libsqlite3-dev libbsd-dev \
  libsecret-tools gnome-keyring openssh-client openssh-sftp-server python3-asyncssh \
  tini dbus-x11 xvfb xauth fonts-dejavu-core desktop-file-utils procps
rustc -V
node --version
npm ci --no-audit --no-fund
node --test src/*.test.js
npm run tauri -- build --bundles deb -- --locked
deb=(src-tauri/target/release/bundle/deb/*.deb)
test "${#deb[@]}" = 1
version=$(node -p 'require("./package.json").version')
test "$(dpkg-deb -f "$deb" Architecture)" = "$arch"
test "$(dpkg-deb -f "$deb" Version)" = "$version"
test "$(dpkg-deb -f "$deb" Package)" = puerto
dpkg-deb --info "$deb"
apt-get install -y --no-install-recommends "./$deb"
desktop-file-validate "$(dpkg -L puerto | grep -E '/usr/share/applications/.*[.]desktop$')"
dpkg -L puerto | grep '/licenses/Electerm.txt$'
ldd /usr/bin/puerto | tee /tmp/puerto-linked.txt
if grep -q 'not found' /tmp/puerto-linked.txt; then exit 1; fi
# Reap orphaned test children even when PID 1 in the CI container is tail.
rusttests=(cargo test --manifest-path src-tauri/Cargo.toml --locked --release --features custom-protocol)
tini -s -- "${rusttests[@]}" -- --test-threads=1
# Collect independent integration failures before deciding whether to release.
failed=0
timeout 100 python3 tests/ssh_local.py || failed=1
timeout 100 python3 tests/sftp_local.py || failed=1
XDG_RUNTIME_DIR="$(mktemp -d)" timeout 90 dbus-run-session -- bash -ec '
  printf %s puerto-ci | gnome-keyring-daemon --unlock --components=secrets
  gnome-keyring-daemon --start --components=secrets
  cargo test --manifest-path src-tauri/Cargo.toml --locked --release --features custom-protocol keychain_round_trip -- --ignored
' || failed=1
# A real, unprivileged WebKit window must create the interactive PTY.
home=$(mktemp -d)
chown nobody "$home"
runuser -u nobody -- env HOME="$home" SHELL=/bin/bash XDG_RUNTIME_DIR="$home" \
  xvfb-run -a dbus-run-session -- bash -ec '
  cd "$HOME"
  /usr/bin/puerto &
  pid=$!
  trap "kill $pid 2>/dev/null || true" EXIT
  for i in {1..60}; do
    kill -0 "$pid"
    if pgrep -P "$pid" -x bash && test -s "$HOME/.local/share/cl.puerto.terminal/puerto.sqlite3"; then
      echo "Puerto launched a local PTY on $(uname -m)"
      exit 0
    fi
    sleep .5
  done
  exit 1
'
test "$failed" -eq 0
mkdir -p packages
cp "$deb" "packages/puerto_${version}_${arch}.deb"
sha256sum packages/*.deb
