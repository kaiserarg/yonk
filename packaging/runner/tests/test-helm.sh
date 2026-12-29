#!/bin/sh
# Tests for the Helm chart in packaging/runner/helm/yonk-runner.
#
# Always (python3 + PyYAML): Chart.yaml and values.yaml parse, appVersion is the
# workspace version, every .Values path a template reads exists in values.yaml,
# and the templates keep the runner's security settings.
# With `helm` on PATH: `helm lint --strict`, and `helm template` with the
# default values must render the same Deployment and NetworkPolicy as
# packaging/runner/kubernetes.yaml (bar the image, names and labels), plus the
# options: networkPolicy.enabled=false, egress rules, extra env, image tag,
# and a missing repo.existingClaim failing the render.
# YONK_TEST_HELM_REQUIRED=1 fails when helm is missing instead of skipping
# (CI sets it in .github/workflows/runner-image.yml).
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$here/../.." && pwd)
chart="$here/helm/yonk-runner"
pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { pass=$((pass + 1)); echo "ok - $*"; }

if ! command -v python3 >/dev/null 2>&1 || ! python3 -c 'import yaml' >/dev/null 2>&1; then
    [ "${YONK_TEST_HELM_REQUIRED:-0}" = 1 ] && fail "python3 with PyYAML is required"
    echo "skip - python3 with PyYAML not available"
    exit 0
fi

python3 - "$chart" "$root/Cargo.toml" <<'PY' || fail "static chart checks"
import os, re, sys, yaml
chart, cargo = sys.argv[1], sys.argv[2]
meta = yaml.safe_load(open(os.path.join(chart, "Chart.yaml")))
assert meta["apiVersion"] == "v2", meta["apiVersion"]
assert meta["name"] == "yonk-runner", meta["name"]
assert re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?", str(meta["version"])), meta["version"]
m = re.search(r'\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"', open(cargo).read(), re.M | re.S)
assert m, "no [workspace.package] version"
assert meta["appVersion"] == m.group(1), \
    f"Chart.yaml appVersion {meta['appVersion']} != workspace version {m.group(1)} (docs/RELEASING.md, section 2)"
values = yaml.safe_load(open(os.path.join(chart, "values.yaml")))
assert values["image"]["repository"] == "ghcr.io/kaiserarg/yonk-runner"
assert values["networkPolicy"]["enabled"] is True and values["networkPolicy"]["egress"] == []
tdir = os.path.join(chart, "templates")
text = {f: open(os.path.join(tdir, f)).read() for f in sorted(os.listdir(tdir))}
for f, t in text.items():
    for path in re.findall(r"\.Values\.([A-Za-z0-9_.]+)", t):
        node = values
        for key in path.split("."):
            assert isinstance(node, dict) and key in node, f"{f}: .Values.{path} is not in values.yaml"
            node = node[key]
dep = text["deployment.yaml"]
for want in ["replicas: 1", "type: Recreate", "automountServiceAccountToken: false",
             "runAsNonRoot: true", "runAsUser: 10001", "fsGroup: 10001", "type: RuntimeDefault",
             "allowPrivilegeEscalation: false", "readOnlyRootFilesystem: true", 'drop: ["ALL"]',
             "mountPath: /work", "mountPath: /tmp", "emptyDir: {}"]:
    assert want in dep, f"deployment.yaml lacks {want!r}"
np = text["networkpolicy.yaml"]
for want in ['policyTypes: ["Ingress", "Egress"]', "ingress: []", "egress: []"]:
    assert want in np, f"networkpolicy.yaml lacks {want!r}"
PY
ok "chart metadata, values paths and security settings"

if ! command -v helm >/dev/null 2>&1; then
    [ "${YONK_TEST_HELM_REQUIRED:-0}" = 1 ] && fail "helm is not on PATH"
    echo "skip - helm not on PATH: lint and render checks not run"
    printf '%d helm chart checks passed\n' "$pass"
    exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

helm lint --strict "$chart" >"$work/lint" 2>&1 || { cat "$work/lint" >&2; fail "helm lint --strict"; }
ok "helm lint --strict"

helm template yonk-runner "$chart" >"$work/default.yaml" || fail "helm template (defaults)"
python3 - "$work/default.yaml" "$here/kubernetes.yaml" <<'PY' || fail "default render differs from kubernetes.yaml"
import copy, sys, yaml
def kinds(path):
    return {d["kind"]: d for d in yaml.safe_load_all(open(path)) if d}
got, want = kinds(sys.argv[1]), kinds(sys.argv[2])
assert set(got) == set(want) == {"Deployment", "NetworkPolicy"}, (list(got), list(want))
def strip_dep(d):
    s = copy.deepcopy(d["spec"])
    sel = s.pop("selector")["matchLabels"]
    labels = s["template"].pop("metadata")["labels"]
    assert sel.items() <= labels.items(), (sel, labels)
    assert labels["app.kubernetes.io/name"] == "yonk-runner", labels
    images = [c.pop("image") for c in s["template"]["spec"]["containers"]]
    return s, sel, images
g, gsel, gimg = strip_dep(got["Deployment"])
w, _, _ = strip_dep(want["Deployment"])
assert g == w, f"Deployment spec differs:\n{yaml.safe_dump(g)}\nvs\n{yaml.safe_dump(w)}"
assert gimg[0].startswith("ghcr.io/kaiserarg/yonk-runner:"), gimg
gn, wn = copy.deepcopy(got["NetworkPolicy"]["spec"]), copy.deepcopy(want["NetworkPolicy"]["spec"])
assert gn.pop("podSelector")["matchLabels"] == gsel, "NetworkPolicy must select the runner pod"
wn.pop("podSelector")
assert gn == wn, (gn, wn)
PY
ok "default render matches kubernetes.yaml (Deployment and NetworkPolicy)"

helm template yonk-runner "$chart" --set networkPolicy.enabled=false >"$work/nonp.yaml" || fail "helm template (no NetworkPolicy)"
helm template ci "$chart" --set image.tag=1.2.3 --set image.repository=registry.example.internal/yonk-runner \
    --set runner.interval=300 --set runner.ciArgs=--strict \
    --set 'runner.extraEnv[0].name=FOO' --set 'runner.extraEnv[0].value=bar' \
    --set 'networkPolicy.egress[0].to[0].ipBlock.cidr=10.0.0.0/8' >"$work/custom.yaml" || fail "helm template (options)"
python3 - "$work/nonp.yaml" "$work/custom.yaml" <<'PY' || fail "option renders"
import sys, yaml
def kinds(path):
    return {d["kind"]: d for d in yaml.safe_load_all(open(path)) if d}
assert set(kinds(sys.argv[1])) == {"Deployment"}
c = kinds(sys.argv[2])
pod = c["Deployment"]["spec"]["template"]["spec"]
ctr = pod["containers"][0]
assert ctr["image"] == "registry.example.internal/yonk-runner:1.2.3", ctr["image"]
env = {e["name"]: e["value"] for e in ctr["env"]}
assert env == {"YONK_RUNNER_INTERVAL": "300", "YONK_CI_ARGS": "--strict", "FOO": "bar"}, env
assert c["Deployment"]["metadata"]["name"] == "ci-yonk-runner"
np = c["NetworkPolicy"]["spec"]
assert np["ingress"] == [] and np["egress"] == [{"to": [{"ipBlock": {"cidr": "10.0.0.0/8"}}]}], np
PY
ok "options: no NetworkPolicy, image, env, egress rules, release-qualified name"

if helm template yonk-runner "$chart" --set repo.existingClaim= >/dev/null 2>"$work/err"; then
    fail "render without repo.existingClaim succeeded"
fi
grep -q "repo.existingClaim" "$work/err" || fail "missing-claim error does not name repo.existingClaim"
ok "a missing repo.existingClaim fails the render"

printf '%d helm chart checks passed\n' "$pass"
