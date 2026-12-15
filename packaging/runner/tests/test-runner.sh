#!/bin/sh
# Tests for the self-hosted runner packaging (packaging/runner/). No network.
#
#   sh packaging/runner/tests/test-runner.sh
#
# Checks yonk-runner against a stub `yonk`, install-runner.sh into a staging
# root, and the static files (Dockerfile, compose, Kubernetes, systemd unit).
# Optional tools run when present: shellcheck, python3 + PyYAML,
# systemd-analyze. YONK_TEST_DOCKER=1 also builds the image and smoke-tests it
# (slow; CI does this in .github/workflows/runner-image.yml).
# Also run by `cargo test -p yonk --test runner_packaging`.

set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$here/../.." && pwd)
runner="$here/yonk-runner"
work=$(mktemp -d 2>/dev/null || mktemp -d -t yonk-runner-test)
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
contains() { # <file> <fixed string>
    grep -F -- "$2" "$1" >/dev/null 2>&1
}

# --- stub yonk ---------------------------------------------------------------
# Records each `yonk ci` call (cwd and args) in $YONK_STUB_LOG and exits with
# $YONK_STUB_EXIT. With YONK_STUB_NO_CI=1 it has no `ci` command, like a
# release from before `yonk ci`.
mkdir -p "$work/bin"
cat >"$work/bin/yonk" <<'STUB'
#!/bin/sh
case $1 in
    --version) echo "yonk 0.0.0-stub"; exit 0 ;;
    ci)
        [ "${YONK_STUB_NO_CI:-0}" = 1 ] && { echo "error: unrecognized subcommand 'ci'" >&2; exit 2; }
        shift
        [ "${1:-}" = --help ] && { echo "usage: yonk ci"; exit 0; }
        printf '%s|%s\n' "$(pwd)" "$*" >>"$YONK_STUB_LOG"
        exit "${YONK_STUB_EXIT:-0}"
        ;;
esac
exit 64
STUB
chmod +x "$work/bin/yonk"

repo="$work/repo"
mkdir -p "$repo"
git -C "$repo" init -q
repo=$(cd "$repo" && pwd -P)

export YONK_STUB_LOG="$work/calls"
run_runner() { # env-prefixed: run_runner [args...]; sets $status, $out
    status=0
    out=$(PATH="$work/bin:$PATH" YONK_REPO="${YONK_REPO:-$repo}" sh "$runner" "$@" 2>&1) || status=$?
}

# --- yonk-runner ---------------------------------------------------------------
: >"$YONK_STUB_LOG"
YONK_CI_ARGS="--fast  --base main" run_runner
[ "$status" -eq 0 ] || fail "runner once: status $status: $out"
[ "$(cat "$YONK_STUB_LOG")" = "$repo|--fast --base main" ] || fail "runner once: calls: $(cat "$YONK_STUB_LOG")"
ok "runs yonk ci once in YONK_REPO with YONK_CI_ARGS"

: >"$YONK_STUB_LOG"
YONK_CI_ARGS="--ignored" run_runner -- --pr "7 8"
[ "$(cat "$YONK_STUB_LOG")" = "$repo|--pr 7 8" ] || fail "runner --: calls: $(cat "$YONK_STUB_LOG")"
ok "arguments after -- replace YONK_CI_ARGS"

: >"$YONK_STUB_LOG"
YONK_STUB_EXIT=3 run_runner
[ "$status" -eq 3 ] || fail "runner once: want exit 3, got $status"
ok "once mode exits with yonk ci's exit code"

run_runner --check
[ "$status" -eq 0 ] || fail "runner --check: $status: $out"
case $out in *"ok: yonk 0.0.0-stub"*) ;; *) fail "runner --check: message: $out" ;; esac
[ "$(wc -l <"$YONK_STUB_LOG")" -eq 1 ] || fail "--check must not run yonk ci"
ok "--check passes and does not run yonk ci"

YONK_STUB_NO_CI=1 run_runner --check
[ "$status" -eq 2 ] || fail "no ci: want exit 2, got $status"
case $out in *"no working \`ci\` command"*) ;; *) fail "no ci: message: $out" ;; esac
ok "refuses a yonk without \`ci\`"

YONK_BIN="$work/missing-yonk" run_runner
[ "$status" -eq 2 ] || fail "missing binary: want 2, got $status"
ok "refuses a missing yonk binary"

YONK_REPO="$work" run_runner
[ "$status" -eq 2 ] || fail "not a repo: want 2, got $status"
case $out in *"not a git repository"*) ;; *) fail "not a repo: message: $out" ;; esac
ok "refuses a YONK_REPO that is not a git repository"

YONK_RUNNER_INTERVAL=1m run_runner
[ "$status" -eq 2 ] || fail "bad interval: want 2, got $status"
ok "refuses a non-numeric YONK_RUNNER_INTERVAL"

run_runner --bogus
[ "$status" -eq 2 ] || fail "unknown arg: want 2, got $status"
run_runner --help
[ "$status" -eq 0 ] || fail "--help: $status"
case $out in *YONK_RUNNER_INTERVAL*) ;; *) fail "--help text: $out" ;; esac
ok "--help documents the settings; unknown flags are refused"

# Loop mode: keeps running after a failing run, stops cleanly on TERM.
: >"$YONK_STUB_LOG"
PATH="$work/bin:$PATH" YONK_REPO="$repo" YONK_RUNNER_INTERVAL=1 YONK_STUB_EXIT=1 \
    sh "$runner" >"$work/loop.out" 2>&1 &
loop=$!
i=0
while [ "$(wc -l <"$YONK_STUB_LOG")" -lt 2 ] && [ $i -lt 100 ]; do
    sleep 0.1
    i=$((i + 1))
done
kill -TERM "$loop"
lstatus=0
wait "$loop" || lstatus=$?
[ "$(wc -l <"$YONK_STUB_LOG")" -ge 2 ] || fail "loop: ran $(wc -l <"$YONK_STUB_LOG") times: $(cat "$work/loop.out")"
[ "$lstatus" -eq 0 ] || fail "loop: TERM exit $lstatus: $(cat "$work/loop.out")"
ok "loop mode repeats after failures and exits 0 on TERM"

# --- install-runner.sh ------------------------------------------------------------
stage="$work/stage"
iout=$(DESTDIR="$stage" PREFIX=/opt/yonk sh "$here/install-runner.sh" "$work/bin/yonk" 2>&1) ||
    fail "install: $iout"
for f in opt/yonk/bin/yonk opt/yonk/bin/yonk-runner; do
    [ -x "$stage/$f" ] || fail "install: $f missing or not executable"
done
unit="$stage/etc/systemd/system/yonk-runner.service"
[ -f "$unit" ] || fail "install: unit missing"
contains "$unit" "ExecStart=/opt/yonk/bin/yonk-runner" || fail "install: unit not rewritten for PREFIX"
contains "$unit" "/usr/local/bin" && fail "install: unit still names /usr/local/bin"
cmp -s "$here/env.example" "$stage/etc/yonk-runner/env" || fail "install: env not installed"
case $iout in *"systemctl enable --now yonk-runner"*) ;; *) fail "install: no next steps: $iout" ;; esac
ok "install-runner.sh stages binary, runner, unit (PREFIX) and env"

echo "YONK_CI_ARGS=--mine" >"$stage/etc/yonk-runner/env"
DESTDIR="$stage" PREFIX=/opt/yonk sh "$here/install-runner.sh" "$work/bin/yonk" >/dev/null 2>&1 ||
    fail "reinstall failed"
contains "$stage/etc/yonk-runner/env" "YONK_CI_ARGS=--mine" || fail "reinstall overwrote env"
ok "reinstall keeps an existing env file"

if DESTDIR="$work/stage2" sh "$here/install-runner.sh" "$work/nope" >/dev/null 2>&1; then
    fail "install with a missing binary succeeded"
fi
if DESTDIR="$work/stage2" PREFIX=relative sh "$here/install-runner.sh" "$work/bin/yonk" >/dev/null 2>&1; then
    fail "install with a relative PREFIX succeeded"
fi
ok "install-runner.sh refuses a missing binary and a relative PREFIX"

# --- static checks ---------------------------------------------------------------
df="$here/Dockerfile"
# shellcheck disable=SC2016 # ${TARGETARCH} is Dockerfile syntax, matched literally
for want in "USER yonk:yonk" 'ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/yonk-runner"]' \
    "cargo build --release --locked -p yonk" "AS prebuilt" "AS release" "AS runtime" \
    'COPY --chmod=0755 packaging/runner/dist/linux-${TARGETARCH}/yonk /usr/local/bin/yonk' \
    "COPY --chmod=0755 packaging/runner/yonk-runner /usr/local/bin/yonk-runner"; do
    contains "$df" "$want" || fail "Dockerfile lacks: $want"
done
[ "$(grep -E '^FROM ' "$df" | tail -n 1)" = "FROM base AS runtime" ] ||
    fail "Dockerfile: the last stage (the default target) must be runtime"
grep -Ei '^(ADD|RUN).*(https?://|curl |wget )' "$df" >/dev/null && fail "Dockerfile downloads at build time"
contains "$here/Dockerfile.dockerignore" "!packaging/runner/yonk-runner" ||
    fail "Dockerfile.dockerignore drops yonk-runner from the context"
ok "Dockerfile: non-root, tini + yonk-runner entrypoint, runtime default, no downloads"

contains "$here/docker-compose.yml" 'network_mode: "none"' || fail "compose must default to no network"
contains "$here/yonk-runner.service" "IPAddressDeny=any" || fail "unit must deny network by default"
contains "$here/yonk-runner.service" "ExecStart=/usr/local/bin/yonk-runner" || fail "unit ExecStart"
contains "$here/kubernetes.yaml" "egress: []" || fail "kubernetes: egress must be denied"
ok "every deployment example defaults to no network"

if command -v python3 >/dev/null 2>&1 && python3 -c 'import yaml' >/dev/null 2>&1; then
    python3 - "$here/docker-compose.yml" "$here/kubernetes.yaml" <<'PY' || fail "YAML checks"
import sys, yaml
compose = yaml.safe_load(open(sys.argv[1]))
svc = compose["services"]["runner"]
assert svc["build"]["dockerfile"] == "packaging/runner/Dockerfile", svc["build"]
assert svc["network_mode"] == "none"
assert any(v["target"] == "/work" for v in svc["volumes"])
docs = [d for d in yaml.safe_load_all(open(sys.argv[2])) if d]
kinds = {d["kind"]: d for d in docs}
assert set(kinds) == {"Deployment", "NetworkPolicy"}, list(kinds)
pod = kinds["Deployment"]["spec"]["template"]["spec"]
assert pod["securityContext"]["runAsUser"] == 10001
assert pod["containers"][0]["volumeMounts"][0]["mountPath"] == "/work"
np = kinds["NetworkPolicy"]["spec"]
assert np["egress"] == [] and np["ingress"] == [] and set(np["policyTypes"]) == {"Ingress", "Egress"}
PY
    ok "compose and Kubernetes YAML parse and match the image contract"
else
    echo "skip - PyYAML not available"
fi

if command -v shellcheck >/dev/null 2>&1; then
    shellcheck -s sh "$runner" "$here/install-runner.sh" "$0" "$here/tests/test-helm.sh" || fail "shellcheck"
    ok "shellcheck"
else
    echo "skip - shellcheck not on PATH"
fi

if command -v systemd-analyze >/dev/null 2>&1; then
    # Only the unit's own syntax matters here; missing binaries and the yonk
    # user are expected on a build machine. On a host with systemd running
    # (CI runners), verify also reports on unrelated system units it loads,
    # so keep only the lines about this unit.
    sa=$(systemd-analyze verify "$here/yonk-runner.service" 2>&1 |
        grep -F 'yonk-runner.service' |
        grep -v -e 'is not executable' -e 'No such file' -e "user 'yonk'" || true)
    [ -z "$sa" ] || fail "systemd-analyze verify: $sa"
    ok "systemd-analyze verify"
else
    echo "skip - systemd-analyze not on PATH"
fi

# --- optional: real image build ---------------------------------------------------
if [ "${YONK_TEST_DOCKER:-0}" = 1 ]; then
    tag="yonk-runner:test-$$"
    docker build -q -f "$here/Dockerfile" -t "$tag" "$root" >/dev/null || fail "docker build"
    docker run --rm --network none --entrypoint yonk "$tag" --version >/dev/null || fail "image: yonk --version"
    docker run --rm --network none --entrypoint yonk-runner "$tag" --help >/dev/null || fail "image: yonk-runner --help"
    [ "$(docker run --rm --network none --entrypoint id "$tag" -u)" = 10001 ] || fail "image: not uid 10001"
    docker rmi -f "$tag" >/dev/null 2>&1 || true
    ok "docker image builds and runs offline as uid 10001"
fi

printf '%d runner packaging checks passed\n' "$pass"
