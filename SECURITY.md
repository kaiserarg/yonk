# Security policy

## Supported versions

Yonk is pre-1.0. Security fixes land on `main` and ship in the next release;
older releases are not patched.

| Version | Supported |
| --- | --- |
| `main` and the latest release | Yes |
| Any earlier release | No: upgrade to the latest release |

## Reporting a vulnerability

Please **do not open a public issue** for a security problem.

Report it privately through GitHub's private vulnerability reporting:
open the repository's **Security** tab and choose **Report a vulnerability**,
or go straight to
<https://github.com/kaiserarg/yonk/security/advisories/new>.
The report stays visible only to you and the maintainers until a fix is
published. See GitHub's guide,
[Privately reporting a security vulnerability](https://docs.github.com/en/code-security/security-advisories/guidance-on-reporting-and-writing-information-about-vulnerabilities/privately-reporting-a-security-vulnerability).

Please include:

- the Yonk version (`yonk --version`) and your platform;
- what an attacker can do, and the steps or input files that show it;
- for merge problems, the base, ours and theirs files (small ones are best).

## What to expect

- **Acknowledgement** within 3 working days.
- **First assessment** (whether we treat it as a vulnerability, and how
  severe it is) within 10 working days.
- **Fix and advisory**: we aim to release a fix within 90 days of the report,
  sooner for severe issues. We publish a GitHub security advisory with the
  fix and credit you, unless you ask us not to.

We will keep you updated in the private advisory thread while we work on it.

## Verify a download

Every release carries signed build provenance: proof that this repository's
release workflow built the file. With the
[GitHub CLI](https://cli.github.com/):

```bash
gh attestation verify yonk-x86_64-unknown-linux-gnu.tar.gz --repo kaiserarg/yonk
```

`SHA256SUMS` on each release lists the archives' checksums, and
`yonk.cdx.json` is the software bill of materials (CycloneDX): every crate in
the binary, with its version, licence and checksum.

## Scope

Yonk runs as a Git merge driver, so it reads file contents that other people
and other agents wrote. Examples of what we treat as security issues:

- input files that make `yonk merge` crash, hang or use unbounded memory, or
  write outside the files Git asked it to write;
- a merge that is reported clean but silently drops or changes code in a way
  an attacker can steer (a crafted false clean merge);
- problems in `yonk mcp`, `yonk setup` / `yonk init`, the agent hooks under
  `integrations/`, `install.sh`, or the release and packaging pipeline.

An ordinary wrong merge or false conflict is a bug, not a vulnerability:
report it with the bug report or false conflict issue forms (see
[CONTRIBUTING.md](CONTRIBUTING.md#reporting-bugs)).
