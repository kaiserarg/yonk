# Merges that git called clean and yonk refused

Git merges a file without a conflict, yonk leaves a conflict in it: is yonk
right? This replays past merges of ten public projects both ways and reads every
such file.

**Result: yonk refused 34 of 6,479 files. In 19 of them git's clean text was
broken and the project had to repair it. In the other 15 yonk was wrong:
git's text was fine.** None was left unsure. The 19 are in 9 merges:

- **7 files were committed as git left them** and a later commit repaired them.
- **12 files were repaired by whoever merged**, before the merge was committed.

Read the count with this: **13 of the 19 are one change in one project**, nestjs/nest's
move to another test library, which met new tests in four merges. Without that
project, git broke 6 of the other 21 refused files.

## The counts

<!-- table -->
| Repo | Merges | Files | Refused | git broke it | yonk is wrong | Unsure |
|---|--:|--:|--:|--:|--:|--:|
| nestjs/nest | 300 | 1228 | 13 | 13 | 0 | 0 |
| typeorm/typeorm | 164 | 616 | 1 | 1 | 0 | 0 |
| pallets/werkzeug | 300 | 742 | 4 | 1 | 3 | 0 |
| pallets/flask | 300 | 779 | 0 | 0 | 0 | 0 |
| prometheus/prometheus | 300 | 698 | 1 | 1 | 0 | 0 |
| etcd-io/etcd | 300 | 742 | 0 | 0 | 0 | 0 |
| rust-lang/cargo | 300 | 522 | 9 | 0 | 9 | 0 |
| tokio-rs/tokio | 99 | 538 | 5 | 3 | 2 | 0 |
| junit-team/junit-framework | 36 | 189 | 1 | 0 | 1 | 0 |
| mockito/mockito | 64 | 425 | 0 | 0 | 0 | 0 |
| **All** | 2163 | 6479 | 34 | 19 | 15 | 0 |
<!-- /table -->

"Merges" are those replayed; "Files" are the files both sides of such a merge
changed.

| | Files |
|---|--:|
| Both merged clean | 4,785 |
| Both left a conflict | 1,219 |
| Only yonk merged clean | 441 |
| Only git merged clean (refused) | 34 |

Of the 4,785 files both merged clean, 4,784 have the same text. The other one is
typeorm `c5228e49`, `src/metadata/RelationMetadata.ts`: git's text declares one
getter twice and yonk's declares it once.

Against the committed file: git's clean text equals it in 4,754 files, yonk's in
5,023. Of the 441 files only yonk merged, 292 equal the committed
file. **The other 149 were not read**: people often change more while they resolve
a conflict, but this run cannot say that none of them is a wrong clean merge.

## Where git broke it

"In the merge" under Repair: the committed file already differs from git's text
in what was broken, so the project never had it broken on its branch.

| Repo | Merge | File | Repair | What happened |
|---|---|---|---|---|
| nestjs/nest | [`5d1b19bca6`](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/test/interceptors/interceptors-consumer.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`5d1b19bca6`](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/core/test/nest-application.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`5d1b19bca6`](https://github.com/nestjs/nest/commit/5d1b19bca65c7b25dd5dc27c0a6384b8015ee43d) | `packages/microservices/test/server/server-grpc.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`c470ddf882`](https://github.com/nestjs/nest/commit/c470ddf882ab650d3dcf1f4e92ea2f6f1311d41d) | `packages/core/test/nest-application.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`f0c95c8d8a`](https://github.com/nestjs/nest/commit/f0c95c8d8a8c1db2486cc60aa6c8617dbde0c238) | `packages/core/test/router/router-execution-context.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`f0c95c8d8a`](https://github.com/nestjs/nest/commit/f0c95c8d8a8c1db2486cc60aa6c8617dbde0c238) | `packages/microservices/test/client/client-kafka.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`f0c95c8d8a`](https://github.com/nestjs/nest/commit/f0c95c8d8a8c1db2486cc60aa6c8617dbde0c238) | `packages/microservices/test/client/client-redis.spec.ts` | in the merge | git dropped the imports of `chai` and `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`f0c95c8d8a`](https://github.com/nestjs/nest/commit/f0c95c8d8a8c1db2486cc60aa6c8617dbde0c238) | `packages/microservices/test/serializers/nats-record.serializer.spec.ts` | in the merge | git dropped the `jsonCodec` constant that one side removed, and kept the other side's test that uses it. |
| nestjs/nest | [`65615baafb`](https://github.com/nestjs/nest/commit/65615baafbadd8e978111ede6630bae0582471bc) | `integration/hooks/e2e/before-app-shutdown.spec.ts` | [`9cf8699892`](https://github.com/nestjs/nest/commit/9cf86998920a50f0fe4616b97db5c81d3f053432) | git dropped the imports of `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`65615baafb`](https://github.com/nestjs/nest/commit/65615baafbadd8e978111ede6630bae0582471bc) | `integration/hooks/e2e/on-app-boostrap.spec.ts` | [`9cf8699892`](https://github.com/nestjs/nest/commit/9cf86998920a50f0fe4616b97db5c81d3f053432) | git dropped the imports of `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`65615baafb`](https://github.com/nestjs/nest/commit/65615baafbadd8e978111ede6630bae0582471bc) | `integration/hooks/e2e/on-app-shutdown.spec.ts` | [`9cf8699892`](https://github.com/nestjs/nest/commit/9cf86998920a50f0fe4616b97db5c81d3f053432) | git dropped the imports of `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`65615baafb`](https://github.com/nestjs/nest/commit/65615baafbadd8e978111ede6630bae0582471bc) | `integration/hooks/e2e/on-module-destroy.spec.ts` | [`9cf8699892`](https://github.com/nestjs/nest/commit/9cf86998920a50f0fe4616b97db5c81d3f053432) | git dropped the imports of `sinon` that one side removed, and kept the other side's code that uses them. |
| nestjs/nest | [`65615baafb`](https://github.com/nestjs/nest/commit/65615baafbadd8e978111ede6630bae0582471bc) | `integration/hooks/e2e/on-module-init.spec.ts` | [`9cf8699892`](https://github.com/nestjs/nest/commit/9cf86998920a50f0fe4616b97db5c81d3f053432) | git dropped the imports of `sinon` that one side removed, and kept the other side's code that uses them. |
| typeorm/typeorm | [`fa7f735a2e`](https://github.com/typeorm/typeorm/commit/fa7f735a2ea9795ffc3871206f67b4ffee5a49d6) | `test/functional/repository/find-methods/repostiory-find-methods.ts` | in the merge | git kept uses of the type `FindOptions` and dropped its import, which one side had replaced. |
| pallets/werkzeug | [`1906efbd45`](https://github.com/pallets/werkzeug/commit/1906efbd45f53641199960137c63b71d37fff21d) | `tests/test_serving.py` | [`537ad8cdc6`](https://github.com/pallets/werkzeug/commit/537ad8cdc68c09818eb20ac0bc2ea5b7b2ae03f2) | git dropped `import sys`, which one side removed as the other began to use it. |
| prometheus/prometheus | [`a660c3db4a`](https://github.com/prometheus/prometheus/commit/a660c3db4a6926400669d63c4dc70102ae5e3120) | `tsdb/db_test.go` | [`4a672b6036`](https://github.com/prometheus/prometheus/commit/4a672b60367169a15c6ecfa305e0fe14ee0ede83) | git declared two tests twice, which Go does not compile. |
| tokio-rs/tokio | [`b2b67cceb1`](https://github.com/tokio-rs/tokio/commit/b2b67cceb10e8e762795d98e0a178361883ec140) | `tokio/tests/fs_uring_cancel_open.rs` | in the merge | git kept a second `mod support` and its `use`, and a module declared twice does not compile. |
| tokio-rs/tokio | [`b2b67cceb1`](https://github.com/tokio-rs/tokio/commit/b2b67cceb10e8e762795d98e0a178361883ec140) | `tokio/tests/fs_uring_completed_then_dropped_before_repoll.rs` | in the merge | git kept a second `mod support` and its `use`, and a module declared twice does not compile. |
| tokio-rs/tokio | [`264e703296`](https://github.com/tokio-rs/tokio/commit/264e703296bccd6783a438815d91055d4517099b) | `tokio/tests/sync_broadcast.rs` | in the merge | git took one side's shorter import list, which lacks `assert_ready`, while the other side added tests that use it. |

## Where yonk was wrong

Every wrong refusal:

- 9 are lockfiles (`Cargo.lock`, `uv.lock`). Yonk leaves them in conflict by
  design rather than merge them line by line; git's text was right in all 9.
- The other 6 are source files, most of them lines that only one side changed.

| Repo | Merge | File | Why git's text is right |
|---|---|---|---|
| pallets/werkzeug | [`decab7ed68`](https://github.com/pallets/werkzeug/commit/decab7ed68c5d6a096b110b63716a097d98ef2c9) | `uv.lock` | The committed lockfile is git's text, and `uv lock --check` at the merge accepts it unchanged. |
| pallets/werkzeug | [`bb45f5d049`](https://github.com/pallets/werkzeug/commit/bb45f5d049078d9ee97de3a2d7f7a28b74ece7cf) | `uv.lock` | The committed lockfile is git's text, and `uv lock --check` at the merge accepts it unchanged. |
| pallets/werkzeug | [`cae6bfa13e`](https://github.com/pallets/werkzeug/commit/cae6bfa13ed478a40894c25ea2b8bcea41261925) | `uv.lock` | The committed lockfile is git's text, and `uv lock --check` at the merge accepts it unchanged. |
| rust-lang/cargo | [`382ecb8707`](https://github.com/rust-lang/cargo/commit/382ecb8707b82592bb7176ba62b07590c29dee35) | `src/compiler/fingerprint/mod.rs` | The committed file is git's text, it passed the project's merge queue and no later commit repairs it. |
| rust-lang/cargo | [`2710fadf20`](https://github.com/rust-lang/cargo/commit/2710fadf20ab9173adb2f79f860143ad8a58b618) | `src/compiler/fingerprint/mod.rs` | The committed file is git's text, it passed the project's merge queue and no later commit repairs it. |
| rust-lang/cargo | [`4f9b520753`](https://github.com/rust-lang/cargo/commit/4f9b52075316e9ced380c8fa492858048d5758b6) | `Cargo.lock` | The committed lockfile is git's text, and `cargo update --workspace --locked` at the merge accepts it unchanged. |
| rust-lang/cargo | [`a0d98898d7`](https://github.com/rust-lang/cargo/commit/a0d98898d76f8094fd370b67b9e85d88aec6d257) | `Cargo.lock` | The committed lockfile is git's text, and `cargo update --workspace --locked` at the merge accepts it unchanged. |
| rust-lang/cargo | [`2d662d919e`](https://github.com/rust-lang/cargo/commit/2d662d919ed8bfca29ac6dd5d6eec3332cf7ec49) | `Cargo.lock` | The committed lockfile is git's text, and `cargo update --workspace --locked` at the merge accepts it unchanged. |
| rust-lang/cargo | [`69eeb6ad94`](https://github.com/rust-lang/cargo/commit/69eeb6ad94c643b6f60cc00ff9a2cc99f27442e2) | `Cargo.lock` | The committed lockfile is git's text, and `cargo update --workspace --locked` at the merge accepts it unchanged. |
| rust-lang/cargo | [`d25c2691af`](https://github.com/rust-lang/cargo/commit/d25c2691af266e6dfb1fe80c4188566e0d1ad925) | `Cargo.lock` | The committed lockfile is git's text, and `cargo update --workspace --locked` at the merge accepts it unchanged. |
| rust-lang/cargo | [`a5b31ebafa`](https://github.com/rust-lang/cargo/commit/a5b31ebafa7ef8c99845d148733594af3324d265) | `Cargo.lock` | The committed lockfile is git's text, and `cargo update --workspace --locked` at the merge accepts it unchanged. |
| rust-lang/cargo | [`e08a81333c`](https://github.com/rust-lang/cargo/commit/e08a81333c510255606e58062a154d7bb29d5288) | `src/cargo/sources/registry/mod.rs` | One side renamed `config` to `gctx`, the other changed other lines, and git's text passed the project's merge queue. |
| tokio-rs/tokio | [`0de05422ce`](https://github.com/tokio-rs/tokio/commit/0de05422ce17e124937bf806111fbed7e68439d5) | `tokio/src/runtime/tests/mod.rs` | Only one side changed the helper module yonk marks; git's text takes that change, as the committed file does, with no later repair of it. |
| tokio-rs/tokio | [`2348f678e6`](https://github.com/tokio-rs/tokio/commit/2348f678e6b2a5e37b596c514b4b1a6ccb090d79) | `tokio/src/sync/mod.rs` | Only one side changed the doc comment lines yonk marks, and git's text keeps them. |
| junit-team/junit-framework | [`522a472725`](https://github.com/junit-team/junit-framework/commit/522a472725952c2147525920205c579138b86d99) | `sample-project/src/test/java/com/example/JUnit4SamplesSuite.java` | git's text combines one side's new list entry with the other's commented-out annotations, was committed, and no later commit repairs it. |

## How it was run

- Repositories, their pinned heads and the cap are in [`repos.toml`](repos.toml).
  For each, the newest 300 two-parent merges that have one merge base and a
  file both sides changed; fewer where the history has fewer.
- A file counts when both sides changed it, or both added it, at the same path.
  Renamed files, symbolic links and submodules are left out.
- Each merge is a real `git merge` in a work tree, once as it is and once with
  yonk as the merge driver, with the `.gitattributes` lines `yonk setup` writes.
- Yonk: commit `02d68ef7ee26` of this repository, release build. Git 2.43.0.
  Run on 2027-01-01.
- Saved per file: names, commits and yes or no. None of the projects' source.
- The verdicts are in [`verdicts.toml`](verdicts.toml), with the repair commit
  and one sentence each. One reader, an AI agent (Claude), judged all 34 from the
  two sides, git's text, the committed file and the next commits that touch it.
  No project was built or tested, except that each lockfile was checked with
  `cargo update --workspace --locked` or `uv lock --check`. "Broken" means a name
  used without its import or declaration, or declared twice.
- A merge whose repair lies in a file only one side changed is not seen here,
  and neither is a break that git and yonk both merge clean.
  [`../main-breaks`](../main-breaks/README.md) starts from repair messages instead.

## Repeat it

Git 2.42 or newer and network; about 20 minutes and under 2 GB of blob-less
clones on a 4-core machine, after the build.

```bash
cargo build --release -p yonk
python3 -I bench/refused-clean/replay.py run --jobs 3   # writes results/<repo>.json
python3 -I bench/refused-clean/replay.py show tokio-rs/tokio b2b67cceb1 tokio/tests/fs_uring_cancel_open.rs
python3 -I bench/refused-clean/replay.py report --write # counts them with verdicts.toml
python3 -m unittest discover -s bench/refused-clean
```

A newer yonk may refuse other files; then `report` names the verdicts that no
longer have a file, and the new files need one.
