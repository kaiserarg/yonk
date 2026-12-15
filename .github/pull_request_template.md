<!--
Thanks for contributing! See CONTRIBUTING.md.
The PR title should be a conventional commit: feat(core): ..., fix(cli): ..., test: ..., docs: ...
-->

## Summary

<!-- What changes and why, in 2 to 5 bullets. Call out decisions a reviewer should check. -->

## Tests

<!-- Which tests cover the change (one per acceptance criterion), and what you ran. -->

## Follow-ups

<!-- Work you noticed but did not do, one bullet per item. Leave empty if none. -->

## Checklist

- [ ] `bash scripts/verify.sh` passes (fmt, clippy -D warnings, tests)
- [ ] Tests added for every behavior change
- [ ] No false clean merge possible: any failure in entity-level merging falls back to the line merge or a conflict, never to a wrong clean result
- [ ] No new `unsafe`, no panics on user input, no network access at runtime
- [ ] Code stays in its feature module; edits to shared files (`Cargo.toml`, `lib.rs`, `main.rs`) are minimal
