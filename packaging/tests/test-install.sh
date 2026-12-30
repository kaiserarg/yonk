#!/bin/sh
# Tests for install.sh and packaging/homebrew/render-formula.sh against a local
# fake release directory. No network. Run from anywhere:
#
#   sh packaging/tests/test-install.sh
#
# Exits non-zero on the first failure. Also run by `cargo test -p yonk`
# (crates/yonk/tests/packaging.rs).

set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d 2>/dev/null || mktemp -d -t yonk-pkg-test)
# shellcheck disable=SC2064 # expand $work now, on purpose
trap "rm -rf '$work'" EXIT INT TERM

pass=0
fail() {
    printf 'FAIL: %s\n' "$1" >&2
    exit 1
}
ok() {
    pass=$((pass + 1))
    printf 'ok - %s\n' "$1"
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

targets="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu x86_64-apple-darwin aarch64-apple-darwin"

# make_release <dir> [nested]: a fake release with one archive per target and
# a SHA256SUMS file. Each fake `yonk` prints its target, so the test can tell
# which archive was installed.
make_release() {
    dir=$1
    mkdir -p "$dir"
    : >"$dir/SHA256SUMS"
    for t in $targets; do
        stage="$work/stage-$t"
        rm -rf "$stage"
        if [ "${2:-}" = nested ]; then
            mkdir -p "$stage/yonk-$t"
            bin="$stage/yonk-$t/yonk"
        else
            mkdir -p "$stage"
            bin="$stage/yonk"
        fi
        printf '#!/bin/sh\necho "yonk 0.0.1 %s"\n' "$t" >"$bin"
        echo licence >"$(dirname "$bin")/LICENSE"
        echo licences >"$(dirname "$bin")/THIRD_PARTY_LICENSES.txt"
        chmod 755 "$bin"
        (cd "$stage" && tar -czf "$dir/yonk-$t.tar.gz" ./*)
        (cd "$dir" && printf '%s  %s\n' "$(sha256 "yonk-$t.tar.gz")" "yonk-$t.tar.gz" >>SHA256SUMS)
    done
}

# run_install <release dir> <install dir> [extra env...]: runs install.sh, output in $work/out
run_install() {
    rel=$1
    dest=$2
    shift 2
    env YONK_DOWNLOAD_URL="$rel" YONK_INSTALL_DIR="$dest" "$@" sh "$root/install.sh" >"$work/out" 2>&1
}

# --- install.sh -------------------------------------------------------------

make_release "$work/rel"

# 1. Detected target: installs the binary for this machine and it runs.
run_install "$work/rel" "$work/bin1" || {
    cat "$work/out"
    fail "install from a local release directory"
}
[ -x "$work/bin1/yonk" ] || fail "binary not installed"
"$work/bin1/yonk" | grep -q '^yonk 0.0.1 ' || fail "installed binary does not run"
grep -q 'checksum verified' "$work/out" || fail "no checksum message"
ok "installs from a local release directory"

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64 | Linux-amd64) want=x86_64-unknown-linux-gnu ;;
    Linux-aarch64 | Linux-arm64) want=aarch64-unknown-linux-gnu ;;
    Darwin-x86_64) want=x86_64-apple-darwin ;;
    Darwin-arm64 | Darwin-aarch64) want=aarch64-apple-darwin ;;
    *) want="" ;;
esac
if [ -n "$want" ]; then
    "$work/bin1/yonk" | grep -q " $want\$" || fail "wrong archive for this machine (want $want)"
    ok "detects OS/arch ($want)"
fi

# 2. Every target can be selected explicitly; a file:// URL also works.
for t in $targets; do
    run_install "file://$work/rel" "$work/bin-$t" YONK_TARGET="$t" || {
        cat "$work/out"
        fail "install $t"
    }
    "$work/bin-$t/yonk" | grep -q " $t\$" || fail "wrong archive for $t"
done
ok "installs each release target (file:// URL)"

# 3. Reinstall over an existing binary.
run_install "$work/rel" "$work/bin1" || fail "reinstall over an existing binary"
ok "reinstalls over an existing binary"

# 4. Archive with the binary in a subdirectory.
make_release "$work/rel-nested" nested
run_install "$work/rel-nested" "$work/bin-nested" || {
    cat "$work/out"
    fail "install from nested archive"
}
[ -x "$work/bin-nested/yonk" ] || fail "nested: binary not installed"
ok "finds the binary in a nested archive"

# 5. Checksum mismatch: refuses and installs nothing.
cp -R "$work/rel" "$work/rel-bad"
for t in $targets; do
    printf 'tampered' >>"$work/rel-bad/yonk-$t.tar.gz"
done
if run_install "$work/rel-bad" "$work/bin-bad"; then
    fail "tampered archive was installed"
fi
grep -q 'checksum mismatch' "$work/out" || fail "no checksum mismatch message"
[ ! -e "$work/bin-bad/yonk" ] || fail "tampered binary left behind"
ok "rejects a checksum mismatch"

# 6. Archive missing from SHA256SUMS: refuses.
cp -R "$work/rel" "$work/rel-nosum"
: >"$work/rel-nosum/SHA256SUMS"
if run_install "$work/rel-nosum" "$work/bin-nosum"; then
    fail "archive without checksum was installed"
fi
grep -q 'no checksum for' "$work/out" || fail "no missing-checksum message"
[ ! -e "$work/bin-nosum/yonk" ] || fail "unverified binary left behind"
ok "rejects an archive missing from SHA256SUMS"

# 7. Missing SHA256SUMS file: refuses.
cp -R "$work/rel" "$work/rel-nofile"
rm "$work/rel-nofile/SHA256SUMS"
if run_install "$work/rel-nofile" "$work/bin-nofile"; then
    fail "installed without a SHA256SUMS file"
fi
[ ! -e "$work/bin-nofile/yonk" ] || fail "unverified binary left behind (no SHA256SUMS)"
ok "rejects a release without SHA256SUMS"

# 8. Unknown target: clean error.
if run_install "$work/rel" "$work/bin-unk" YONK_TARGET=riscv64-unknown-linux-gnu; then
    fail "installed an unknown target"
fi
grep -q 'not found' "$work/out" || fail "no not-found message for unknown target"
ok "fails cleanly for a target with no archive"

# 9. Default install dir is ~/.local/bin.
mkdir -p "$work/home"
env -u YONK_INSTALL_DIR HOME="$work/home" YONK_DOWNLOAD_URL="$work/rel" \
    sh "$root/install.sh" >"$work/out" 2>&1 || {
    cat "$work/out"
    fail "install to default dir"
}
[ -x "$work/home/.local/bin/yonk" ] || fail "default dir is not ~/.local/bin"
ok "defaults to ~/.local/bin"

# --- render-formula.sh -------------------------------------------------------

render="$root/packaging/homebrew/render-formula.sh"

sh "$render" v1.2.3 "$work/rel/SHA256SUMS" >"$work/yonk.rb" || fail "render formula"
grep -q 'releases/download/v1.2.3/' "$work/yonk.rb" || fail "formula version"
# brew reads the version from the URL; an explicit stanza fails brew audit --strict.
if grep -q '^ *version ' "$work/yonk.rb"; then
    fail "formula has a redundant version stanza"
fi
if grep -q '@[A-Z0-9_]*@' "$work/yonk.rb"; then
    fail "placeholder left in formula"
fi
for t in $targets; do
    sha=$(awk -v f="yonk-$t.tar.gz" '$2 == f { print $1 }' "$work/rel/SHA256SUMS")
    grep -q "releases/download/v1.2.3/yonk-$t.tar.gz" "$work/yonk.rb" || fail "formula url for $t"
    grep -q "sha256 \"$sha\"" "$work/yonk.rb" || fail "formula sha256 for $t"
done
grep -q 'generate_completions_from_executable(bin/"yonk", "completions")' "$work/yonk.rb" ||
    fail "formula does not install the shell completions"
ok "renders the formula from SHA256SUMS"

if command -v ruby >/dev/null 2>&1; then
    ruby -c "$work/yonk.rb" >/dev/null || fail "rendered formula is not valid Ruby"
    ok "rendered formula is valid Ruby (ruby -c)"
fi

grep -v 'apple-darwin' "$work/rel/SHA256SUMS" >"$work/partial-sums"
if sh "$render" 1.2.3 "$work/partial-sums" >"$work/partial.rb" 2>/dev/null; then
    fail "rendered a formula with missing checksums"
fi
[ ! -s "$work/partial.rb" ] || fail "partial formula written to stdout"
ok "refuses to render with a missing checksum"

if sh "$render" '1.2.3/evil' "$work/rel/SHA256SUMS" >/dev/null 2>&1; then
    fail "accepted an invalid version"
fi
ok "rejects an invalid version"

# --- audit-formula.sh (brew stubbed; the real brew runs in brew-audit.yml) ---

audit="$root/packaging/homebrew/audit-formula.sh"

# A fake brew that logs its calls, keeps the "tap" in $work/fake-tap and fails
# `brew audit` when FAKE_AUDIT_FAIL=1.
cat >"$work/fake-brew" <<'BREW'
#!/bin/sh
printf '%s\n' "$*" >>"$FAKE_LOG"
case "$1" in
    --repository) printf '%s\n' "$FAKE_TAP" ;;
    tap-new) mkdir -p "$FAKE_TAP/Formula" ;;
    untap) rm -rf "$FAKE_TAP" ;;
    audit)
        cp "$FAKE_TAP/Formula/yonk.rb" "$FAKE_TAP.audited.rb"
        [ "${FAKE_AUDIT_FAIL:-0}" != 1 ]
        ;;
esac
BREW
chmod 755 "$work/fake-brew"

run_audit() {
    : >"$work/brew.log"
    env BREW="$work/fake-brew" FAKE_LOG="$work/brew.log" FAKE_TAP="$work/fake-tap" \
        "$@" >"$work/out" 2>&1
}

run_audit sh "$audit" v1.2.3 "$work/rel/SHA256SUMS" || {
    cat "$work/out"
    fail "audit-formula with a passing audit"
}
grep -q '^tap-new ' "$work/brew.log" || fail "audit-formula did not create a tap"
grep -q '^audit --strict --formula yonk-audit/local/yonk$' "$work/brew.log" ||
    fail "audit-formula did not run brew audit --strict"
grep -q '^untap ' "$work/brew.log" || fail "audit-formula did not remove the tap"
[ ! -e "$work/fake-tap" ] || fail "audit-formula left the tap behind"
grep -q 'releases/download/v1.2.3/' "$work/fake-tap.audited.rb" || fail "audited formula has the wrong version"
if grep -q '@[A-Z0-9_]*@' "$work/fake-tap.audited.rb"; then
    fail "audited formula has a placeholder"
fi
ok "audit-formula renders into a temporary tap and runs brew audit --strict"

run_audit sh "$audit" || fail "audit-formula without SHA256SUMS"
grep -q '^audit --strict ' "$work/brew.log" || fail "placeholder audit did not run"
ok "audit-formula audits the template without a release"

run_audit env YONK_AUDIT_ONLINE=1 YONK_AUDIT_INSTALL=1 sh "$audit" 1.2.3 "$work/rel/SHA256SUMS" ||
    fail "audit-formula online + install"
grep -q '^audit --strict --online ' "$work/brew.log" || fail "no --online audit"
grep -q '^install --formula yonk-audit/local/yonk$' "$work/brew.log" || fail "no brew install"
grep -q '^test yonk-audit/local/yonk$' "$work/brew.log" || fail "no brew test"
ok "audit-formula runs online audit, install and test on request"

if run_audit env FAKE_AUDIT_FAIL=1 sh "$audit"; then
    fail "audit-formula passed a failing brew audit"
fi
grep -q 'brew audit failed' "$work/out" || fail "no audit failure message"
[ ! -e "$work/fake-tap" ] || fail "tap left behind after a failed audit"
ok "audit-formula fails when brew audit fails"

if run_audit sh "$audit" 1.2.3 "$work/partial-sums"; then
    fail "audit-formula audited a half-rendered formula"
fi
if grep -q '^audit' "$work/brew.log"; then
    fail "brew audit ran on a formula that did not render"
fi
ok "audit-formula refuses a release with missing checksums"

if env BREW="$work/no-such-brew" sh "$audit" >"$work/out" 2>&1; then
    fail "audit-formula passed without brew"
fi
grep -q 'brew not found' "$work/out" || fail "no brew-not-found message"
ok "audit-formula fails cleanly without brew"

printf '%s passed\n' "$pass"
