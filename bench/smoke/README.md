# Bench smoke

`bash bench/smoke/run.sh` replays the newest 50 merges of each repo pinned in `thresholds.toml` (clones cached under `$TMPDIR/yonk-bench-smoke`; `YONK=path` skips the release build) and exits 1 if Yonk adds any conflict over git or a known false clean merge reappears.
Caught breaks (`caught_breaks`: files git merges cleanly into a broken reference, which Yonk rightly conflicts on) are listed but are not conflicts added; `max_caught_breaks` in `thresholds.toml` can cap them.
`check.py` does the checking (`python3 -m unittest discover -s bench/smoke` runs its offline tests); thresholds, pinned repos and the known false clean merges live in `thresholds.toml`.
