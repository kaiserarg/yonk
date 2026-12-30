#!/usr/bin/env bash
# Install smoke test: installs `yonk` through every channel from LOCAL
# artifacts built from this checkout, and checks that each installed binary
# prints `yonk <workspace version>` for `yonk --version`. Publishes nothing and
# downloads nothing from GitHub, npm or PyPI: every channel reads a fake
# release directory, local npm tarballs or a local wheel.
#
#   YONK_BIN=target/release/yonk bash packaging/tests/smoke-install.sh
#
# Channels (YONK_SMOKE_CHANNELS, default all of them):
#   curl      install.sh from a fake GitHub Release directory
#   npm       `npm install` of the staged yonk-cli + platform tarballs, then npx
#   uvx       `uvx --from <wheel> yonk`, then its `yonk-cli` launcher
#   pipx      `pipx install <wheel>`
#   brew      the rendered Homebrew formula, pointed at file:// archives,
#             installed from a throwaway local tap
#   binstall  `cargo binstall` with the crate's [package.metadata.binstall],
#             its `{ repo }` pointed at a local HTTPS server
#
# Environment:
#   YONK_BIN             the built binary (required)
#   YONK_WHEEL_DIR       directory holding the yonk wheel for this machine; when
#                        unset, the wheel is built with maturin if it is on PATH
#   YONK_SMOKE_CHANNELS  space-separated subset of the channels above
#   YONK_SMOKE_REQUIRE   1: a channel whose tool is missing fails instead of
#                        being skipped (CI sets this)
#   CARGO_BINSTALL       cargo-binstall binary (default: on PATH)
#
# Run by the workflow in .github/workflows/install-smoke.yml with every tool
# installed (once copied to .github/workflows/), and by
# `cargo test -p yonk --test install_channels` for the channels whose tools
# are present.

set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d 2>/dev/null || mktemp -d -t yonk-smoke)
server_pid=""
brew_tap=""
cleanup() {
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    if [ -n "$brew_tap" ]; then
        brew uninstall --force --formula "$brew_tap/yonk" >/dev/null 2>&1 || true
        brew untap --force "$brew_tap" >/dev/null 2>&1 || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

channels=${YONK_SMOKE_CHANNELS:-curl npm uvx pipx brew binstall}
require=${YONK_SMOKE_REQUIRE:-0}
passed=0
skipped=0

fail() {
    printf 'FAIL: %s\n' "$1" >&2
    exit 1
}
ok() {
    passed=$((passed + 1))
    printf 'ok - %s\n' "$1"
}
# skip <channel> <reason>: skips, or fails when YONK_SMOKE_REQUIRE=1.
skip() {
    if [ "$require" = 1 ]; then
        fail "$1: $2 (YONK_SMOKE_REQUIRE=1)"
    fi
    skipped=$((skipped + 1))
    printf 'skip - %s: %s\n' "$1" "$2"
}
have() {
    command -v "$1" >/dev/null 2>&1
}

sha256() {
    if have sha256sum; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

# The workspace version, which every channel must report.
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' "$root/Cargo.toml" | head -n 1)
[ -n "$version" ] || fail "no version in [workspace.package] of Cargo.toml"
want="yonk $version"

# check_version <channel> <command...>: the command must print exactly $want.
check_version() {
    label=$1
    shift
    # stdout only: launchers such as uvx log to stderr.
    out=$("$@" --version 2>"$work/version.err") || fail "$label: \`$* --version\` failed: $out $(cat "$work/version.err")"
    [ "$out" = "$want" ] || fail "$label: \`$* --version\` printed '$out', want '$want'"
    ok "$label installs yonk $version and runs --version"
}

bin=${YONK_BIN:-}
[ -n "$bin" ] || fail "set YONK_BIN to the built yonk binary"
[ -x "$bin" ] || fail "YONK_BIN=$bin is not an executable file"
bin=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")
check_version "YONK_BIN" "$bin"

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64 | Linux-amd64) target=x86_64-unknown-linux-gnu npm_key=linux-x64 ;;
    Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-gnu npm_key=linux-arm64 ;;
    Darwin-x86_64) target=x86_64-apple-darwin npm_key=darwin-x64 ;;
    Darwin-arm64 | Darwin-aarch64) target=aarch64-apple-darwin npm_key=darwin-arm64 ;;
    *) fail "no release target for $(uname -s)-$(uname -m)" ;;
esac

# A fake GitHub Release laid out like github.com, so the same tree serves
# install.sh (directory), the formula (file://) and cargo-binstall (HTTPS):
#   $work/srv/kaiserarg/yonk/releases/download/v<version>/{yonk-<target>.tar.gz,SHA256SUMS}
# Every unix target gets an archive (the formula renderer needs all four
# checksums); all of them hold this machine's binary.
srv=$work/srv
rel=$srv/kaiserarg/yonk/releases/download/v$version
mkdir -p "$rel" "$work/stage"
cp "$bin" "$work/stage/yonk"
chmod 755 "$work/stage/yonk"
cp "$root/LICENSE" "$work/stage/LICENSE"
echo licences >"$work/stage/THIRD_PARTY_LICENSES.txt"
: >"$rel/SHA256SUMS"
for t in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-apple-darwin aarch64-apple-darwin; do
    tar -C "$work/stage" -czf "$rel/yonk-$t.tar.gz" yonk LICENSE THIRD_PARTY_LICENSES.txt
    printf '%s  %s\n' "$(sha256 "$rel/yonk-$t.tar.gz")" "yonk-$t.tar.gz" >>"$rel/SHA256SUMS"
done

wants() {
    case " $channels " in *" $1 "*) return 0 ;; *) return 1 ;; esac
}

# --- curl | sh ---------------------------------------------------------------
if wants curl; then
    YONK_DOWNLOAD_URL="$rel" YONK_INSTALL_DIR="$work/curl-bin" sh "$root/install.sh" >"$work/out" 2>&1 || {
        cat "$work/out"
        fail "curl: install.sh failed"
    }
    check_version curl "$work/curl-bin/yonk"
fi

# --- npm / npx ---------------------------------------------------------------
if wants npm; then
    if ! have node || ! have npm; then
        skip npm "node or npm not found"
    else
        node "$root/npm/scripts/stage.mjs" --out "$work/npm" "$npm_key=$bin" >/dev/null
        for d in "$npm_key" yonk-cli; do
            (cd "$work/npm/$d" && npm pack --silent --pack-destination "$work/npm" >/dev/null)
        done
        main_tgz="$work/npm/yonk-cli-$version.tgz"
        plat_tgz="$work/npm/yonk-$npm_key-$version.tgz"
        [ -f "$main_tgz" ] || fail "npm: $main_tgz was not packed (version drift?)"
        [ -f "$plat_tgz" ] || fail "npm: $plat_tgz was not packed"
        mkdir -p "$work/npm-prefix"
        # --offline: the other platforms' optional packages are skipped, and
        # nothing is fetched from the registry.
        (cd "$work/npm-prefix" &&
            npm install --offline --no-audit --no-fund --no-save "$plat_tgz" "$main_tgz" >"$work/out" 2>&1) || {
            cat "$work/out"
            fail "npm: install of the local tarballs failed"
        }
        check_version npm "$work/npm-prefix/node_modules/.bin/yonk"
        cd "$work/npm-prefix"
        check_version npx npx --offline --no-install yonk
        cd "$root"
    fi
fi

# --- PyPI wheel: uvx and pipx -----------------------------------------------
wheel=""
find_wheel() {
    [ -n "$wheel" ] && return 0
    dir=${YONK_WHEEL_DIR:-}
    if [ -z "$dir" ]; then
        have maturin || return 1
        dir=$work/wheels
        (cd "$root/packaging/pypi" && maturin build --release --locked --out "$dir") >"$work/maturin.log" 2>&1 || {
            cat "$work/maturin.log"
            fail "pypi: maturin build failed"
        }
    fi
    for f in "$dir"/yonk_cli-"$version"-*.whl; do
        [ -f "$f" ] && wheel=$f && break
    done
    [ -n "$wheel" ] || fail "pypi: no yonk_cli-$version-*.whl in $dir (version drift?)"
}

if wants uvx; then
    if ! have uvx; then
        skip uvx "uvx not found"
    elif ! find_wheel; then
        skip uvx "no YONK_WHEEL_DIR and no maturin to build the wheel"
    else
        check_version uvx env UV_CACHE_DIR="$work/uv-cache" uvx --offline --from "$wheel" yonk
        # What `uvx yonk-cli` runs once the package is on PyPI.
        check_version "uvx yonk-cli" env UV_CACHE_DIR="$work/uv-cache" uvx --offline --from "$wheel" yonk-cli
    fi
fi

if wants pipx; then
    if ! have pipx; then
        skip pipx "pipx not found"
    elif ! find_wheel; then
        skip pipx "no YONK_WHEEL_DIR and no maturin to build the wheel"
    else
        PIPX_HOME="$work/pipx" PIPX_BIN_DIR="$work/pipx/bin" PIPX_MAN_DIR="$work/pipx/man" \
            pipx install "$wheel" >"$work/out" 2>&1 || {
            cat "$work/out"
            fail "pipx: install of the local wheel failed"
        }
        check_version pipx "$work/pipx/bin/yonk"
    fi
fi

# --- Homebrew ----------------------------------------------------------------
if wants brew; then
    if ! have brew; then
        skip brew "brew not found"
    elif [ "$(id -u)" = 0 ]; then
        skip brew "brew refuses to run as root"
    else
        sh "$root/packaging/homebrew/render-formula.sh" "$version" "$rel/SHA256SUMS" >"$work/yonk.rb" ||
            fail "brew: render-formula.sh failed"
        gh_base="https://github.com/kaiserarg/yonk/releases/download/v$version/"
        grep -q "$gh_base" "$work/yonk.rb" || fail "brew: formula does not download from $gh_base"
        sed "s#$gh_base#file://$rel/#" "$work/yonk.rb" >"$work/yonk-local.rb"
        if grep -q 'https://github.com/kaiserarg/yonk/releases' "$work/yonk-local.rb"; then
            fail "brew: formula still points at GitHub after rewriting to file://"
        fi
        brew_tap=yonk-smoke/local
        brew untap --force "$brew_tap" >/dev/null 2>&1 || true
        brew tap-new --no-git "$brew_tap" >/dev/null || fail "brew: tap-new failed"
        cp "$work/yonk-local.rb" "$(brew --repository "$brew_tap")/Formula/yonk.rb"
        HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ANALYTICS=1 HOMEBREW_NO_INSTALL_CLEANUP=1 \
            brew install --formula "$brew_tap/yonk" >"$work/out" 2>&1 || {
            cat "$work/out"
            fail "brew: install from the local tap failed"
        }
        check_version brew "$(brew --prefix "$brew_tap/yonk")/bin/yonk"
    fi
fi

# --- cargo binstall ----------------------------------------------------------
if wants binstall; then
    binstall=${CARGO_BINSTALL:-cargo-binstall}
    if ! have "$binstall"; then
        skip binstall "cargo-binstall not found"
    elif ! have openssl || ! have python3; then
        skip binstall "openssl or python3 not found (needed for the local HTTPS server)"
    else
        # cargo-binstall only downloads over HTTPS: a throwaway CA and a
        # 127.0.0.1 certificate for a local server over the fake release.
        tls=$work/tls
        mkdir -p "$tls"
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1 \
            -keyout "$tls/ca.key" -out "$tls/ca.pem" -subj /CN=yonk-smoke-ca >/dev/null 2>&1 ||
            fail "binstall: could not create a CA"
        openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
            -keyout "$tls/key.pem" -out "$tls/leaf.csr" -subj /CN=localhost >/dev/null 2>&1 ||
            fail "binstall: could not create a key"
        printf 'subjectAltName=IP:127.0.0.1,DNS:localhost\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' >"$tls/ext.cnf"
        openssl x509 -req -in "$tls/leaf.csr" -CA "$tls/ca.pem" -CAkey "$tls/ca.key" -CAcreateserial \
            -days 1 -out "$tls/cert.pem" -extfile "$tls/ext.cnf" >/dev/null 2>&1 ||
            fail "binstall: could not sign the server certificate"
        cat >"$work/serve.py" <<'PY'
import functools, http.server, ssl, sys
root, port_file, cert, key = sys.argv[1:5]
http.server.SimpleHTTPRequestHandler.protocol_version = "HTTP/1.1"
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=root)
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(cert, key)
server.socket = ctx.wrap_socket(server.socket, server_side=True)
with open(port_file + ".tmp", "w") as f:
    f.write(str(server.server_address[1]))
import os
os.replace(port_file + ".tmp", port_file)
server.serve_forever()
PY
        python3 -I "$work/serve.py" "$srv" "$work/port" "$tls/cert.pem" "$tls/key.pem" >"$work/server.log" 2>&1 &
        server_pid=$!
        for _ in $(seq 1 50); do
            [ -s "$work/port" ] && break
            sleep 0.1
        done
        [ -s "$work/port" ] || {
            cat "$work/server.log"
            fail "binstall: the local HTTPS server did not start"
        }
        port=$(cat "$work/port")

        # The crate manifest as published, except that `{ repo }` is the local
        # server and the workspace-inherited fields are spelled out.
        crate=$work/binstall-crate
        mkdir -p "$crate"
        sed -e "s#^version.workspace = true#version = \"$version\"#" \
            -e "s#^repository.workspace = true#repository = \"https://127.0.0.1:$port/kaiserarg/yonk\"#" \
            "$root/crates/yonk/Cargo.toml" | grep -v 'workspace = true' >"$crate/Cargo.toml"
        grep -q '^\[package.metadata.binstall\]' "$crate/Cargo.toml" ||
            fail "binstall: crates/yonk/Cargo.toml has no [package.metadata.binstall]"

        env -u HTTPS_PROXY -u https_proxy -u ALL_PROXY -u all_proxy \
            "$binstall" binstall --manifest-path "$crate" --strategies crate-meta-data \
            --no-confirm --no-track --disable-telemetry --root-certificates "$tls/ca.pem" \
            --targets "$target" --install-path "$work/binstall-bin" yonk >"$work/out" 2>&1 || {
            cat "$work/out"
            fail "binstall: cargo binstall from the local release failed"
        }
        check_version binstall "$work/binstall-bin/yonk"
    fi
fi

printf '%s passed, %s skipped\n' "$passed" "$skipped"
