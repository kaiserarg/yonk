# Full agent-PR bench: BerriAI/litellm

The full `bench/run.sh` over every BerriAI/litellm entry of `bench/agent-prs/corpus.toml`,
one of the 12 repos that `bench/runs/20261225T164533Z-agent-prs-19-repos/` left out for lack
of time. The Yonk binary has the same sha256 as in that run, and weave, Mergiraf and git
have the same versions (`build.json`), so the rows can be combined.

| Repo | Landed merges | Pairs | Status |
|---|--:|--:|---|
| BerriAI/litellm | 18 | 80 | finished |

Every entry ran, with none skipped, for Yonk, weave and Mergiraf, so every tool's half
counts. The git baseline is part of each of those runs.

| Tool | Git conflicts | Removed | Added over git |
|---|--:|--:|--:|
| Yonk | 32 | 13 | 4 |
| weave | 32 | 7 | 3 |
| Mergiraf | 32 | 8 | 1 |

All of these are in the pairs: git conflicts none of the 18 landed merges, and neither does
a tool. Only the files under "What was read" were read by hand, so there is no
`checks.json`, and a removed conflict here is a count, not a verdict.

- `<slug>.bench.json`, `<slug>.meta.json`: Yonk; `@weave` and `@mergiraf`: the rivals.
  `-pairs` is the pairs of agent pull requests.
- `corpus.toml`: the entries that ran. `tools.json`: the driver lines.
- The times in the meta files don't compare the tools' speed.

## What was read

Every file that a tool conflicts and git merges cleanly. The bench suspects no false clean
merge; reading these files found one.

| Merge (PRs) | File | Tool | Reading |
|---|---|---|---|
| `906ed3cad5cf` (#40009, #40047) | `tests/e2e/proxy_client.py` | weave, Mergiraf | **Right to conflict; git's and Yonk's clean file is a false clean merge.** Each side adds its own `Converged`, `NotConverged`, `await_converged`, `await_converged_everywhere` and `ProxyClient.read_back_everywhere`, in different places. The merged file defines each twice and the later one wins: one side's `read_back_everywhere` then calls an `await_converged_everywhere` that takes other arguments. Yonk falls back to its line merge, exits 0 and reports `duplicate-definition` findings. All three tools and git conflict another file of the same merge, `test_proxy_client.py` |
| `2be01c302118` (#50486, #55848), `696ca57bbdfd` (#50512, #50486) | `router_rust/core.py` | Yonk | False conflict: one side moves the body of `attempt` into `_routed_attempt`, the other edits lines that git keeps, all of them, in the moved body |
| `1a5e82f320a4` (#53065, #50130) | `proxy/proxy_server.py` | Yonk | False conflict: one side edits much of `_proxy_lifespan`, the other adds an `ldap_sync` check to it; git's file holds both edits |
| `3192cd609e2c` (#43329, #44927) | `uv.lock` | Yonk | False conflict: one side adds `sentry-sdk` to the `litellm` package's metadata, the other raises the `openai` bound there; git's file is the union |
| `f00a2dee1181` (#57084, #57668) | `litellm_core_utils/litellm_logging.py` | weave | False conflict: one side makes two functions public by renaming them, the other edits elsewhere; no old name is left in git's file |
| `ec4ac415f646` (#58872, #58959) | `main.py` | weave | False conflict: one side moves parts of `completion` into helpers, the other edits lines that git keeps in the moved code |

"False conflict" means git's text was read and nothing wrong was found; no project was
built or tested.

Driver errors: 0 for weave and Mergiraf. Yonk merges in the bench process, so its files
have no such count.

Against `replay.json` of the 19-repo run, git conflicts the same 32 files, and Yonk and
weave leave the same ones. Mergiraf leaves one more here,
`litellm/proxy/_lazy_openapi_snapshot.json` in `7e1f17b50318`: the file is 1.4 MB, and
Mergiraf stops after 10 seconds by default. Run alone it took about 11 seconds here and
merged the file when given 120.

## Commands

Yonk was built from source at `961aa46d3f64d098d5ff956f8b651c2f39d0d884` with
`cargo build --release -p yonk --locked`. One repo ran at a time, at `--jobs 2`.

```bash
D=bench/runs/agent-prs-19-full-litellm
A=bench/runs/agent_pairs_replay.py
T="--yonk YONK --weave PATH/weave-driver --mergiraf PATH/mergiraf"
python3 -I $A corpus --out CORPUS --only BerriAI/litellm
# For R = BerriAI/litellm, then BerriAI/litellm+pairs:
python3 -I $A prepare --config CORPUS --work WORK --only R
bash bench/run.sh --config CORPUS --only R --filter blob:none --jobs 2 --why \
  --tools git,yonk,weave,mergiraf $T --work WORK --out WORK/out.json --markdown WORK/out.md
python3 -I $A extract --config CORPUS --work WORK --only R $T
python3 -I $A strip WORK

# The tables, offline, from the saved JSON:
python3 -I bench/aggregate.py combine $D/corpus.toml $D out.json out.md --tools git,yonk,weave,mergiraf
python3 -I $A report $D
```
