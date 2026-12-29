# Arch Linux (AUR) packages

| Package | PKGBUILD | Installs |
| --- | --- | --- |
| `yonk` | `yonk/PKGBUILD` | built from the crates.io tarball (`cargo build --frozen --release`) |
| `yonk-bin` | `yonk-bin/PKGBUILD` | the release binary (`yonk-<arch>-unknown-linux-gnu.tar.gz`, x86_64 and aarch64) |

The two conflict with each other; `yonk-bin` provides `yonk`.

```sh
yay -S yonk        # or: paru -S yonk-bin
yonk setup
```

## Release steps

After the GitHub Release and the crates.io publish for `v<version>` exist:

```sh
packaging/aur/update.sh                 # version from Cargo.toml; downloads SHA256SUMS and the .crate
# or offline: packaging/aur/update.sh <version> SHA256SUMS yonk-<version>.crate
```

`update.sh` rewrites `pkgver`, `pkgrel` (back to 1 on a new version) and the
`sha256sums` in both PKGBUILDs and `.SRCINFO` files, and changes nothing when
a checksum is missing or malformed. Commit the result, then copy each
directory's `PKGBUILD` and `.SRCINFO` into its AUR git repo
(`ssh://aur@aur.archlinux.org/yonk.git`, `.../yonk-bin.git`) and push. On an
Arch machine, `makepkg --printsrcinfo` should print the committed `.SRCINFO`
(field order aside) and `namcap PKGBUILD` should be clean.

Until the first release the checksums are the placeholder
`FILLED_BY_UPDATE_SH`, so makepkg refuses to build them unverified.

`cargo test -p yonk --test packaging_aur` checks that `pkgver` equals the
crate version, that `.SRCINFO` matches its PKGBUILD, runs each PKGBUILD's
`check()` and `package()` against a locally built `yonk`, and exercises
`update.sh` on fixtures. makepkg itself is not run in CI.
