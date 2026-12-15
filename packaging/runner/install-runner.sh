#!/bin/sh
# Install the self-hosted Yonk runner on a Linux host with systemd:
#
#   sudo sh packaging/runner/install-runner.sh [path/to/yonk]
#
# Installs yonk and yonk-runner to $PREFIX/bin, the unit to
# /etc/systemd/system/yonk-runner.service and a starter /etc/yonk-runner/env
# (kept if it exists), and creates the `yonk` system user. It never downloads
# anything and never starts the service; it prints the commands to do so.
#
#   PREFIX   install prefix (default /usr/local)
#   DESTDIR  stage into this root instead of / (packagers, tests); skips the
#            user creation

set -eu

here=$(cd "$(dirname "$0")" && pwd)
PREFIX=${PREFIX:-/usr/local}
DESTDIR=${DESTDIR:-}

log() {
    printf 'install-runner: %s\n' "$*"
}

die() {
    printf 'install-runner: error: %s\n' "$*" >&2
    exit 1
}

case $PREFIX in
    /*) ;;
    *) die "PREFIX must be an absolute path: $PREFIX" ;;
esac

src=${1:-}
if [ -z "$src" ]; then
    src=$(command -v yonk 2>/dev/null) || die "no yonk binary given and none on PATH"
fi
[ -f "$src" ] || die "not a file: $src"
[ -x "$src" ] || die "not executable: $src"

bindir="$DESTDIR$PREFIX/bin"
unitdir="$DESTDIR/etc/systemd/system"
confdir="$DESTDIR/etc/yonk-runner"
mkdir -p "$bindir" "$unitdir" "$confdir"

# Copy, then rename, so a running runner never sees a half-written binary.
install_file() { # <src> <dest> <mode>
    cp "$1" "$2.tmp.$$"
    chmod "$3" "$2.tmp.$$"
    mv -f "$2.tmp.$$" "$2"
}

if [ "$(cd "$(dirname "$src")" && pwd)/$(basename "$src")" != "$bindir/yonk" ]; then
    install_file "$src" "$bindir/yonk" 0755
fi
install_file "$here/yonk-runner" "$bindir/yonk-runner" 0755

sed "s#/usr/local/bin/#$PREFIX/bin/#g" "$here/yonk-runner.service" >"$unitdir/yonk-runner.service.tmp.$$"
chmod 0644 "$unitdir/yonk-runner.service.tmp.$$"
mv -f "$unitdir/yonk-runner.service.tmp.$$" "$unitdir/yonk-runner.service"

if [ -e "$confdir/env" ]; then
    log "keeping existing $confdir/env"
else
    install_file "$here/env.example" "$confdir/env" 0644
fi

if [ -z "$DESTDIR" ]; then
    if ! id yonk >/dev/null 2>&1; then
        useradd --system --home-dir /var/lib/yonk-runner --no-create-home \
            --shell /usr/sbin/nologin yonk || die "could not create user yonk (run as root)"
    fi
fi

log "installed $("$bindir/yonk" --version 2>/dev/null || echo yonk) to $bindir"
cat <<NEXT
Next:
  1. Edit /etc/yonk-runner/env (YONK_REPO, YONK_CI_ARGS) and put a git checkout
     owned by user yonk at YONK_REPO.
  2. sudo systemctl daemon-reload && sudo systemctl enable --now yonk-runner
  3. journalctl -u yonk-runner -f
NEXT
