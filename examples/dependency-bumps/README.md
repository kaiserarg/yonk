# Dependencies: two branches bump the same packages

Not every merge conflict is in code. Dependabot, Renovate and agents that
"update the dependencies" bump versions on parallel branches, and the version
lines sit next to each other, so Git's line merge conflicts on almost every
pair of such branches. This example has two such files:

- `package.json`: one branch bumps `express`, `pg` and `typescript`, the
  other bumps `express` (further), `zod` and `vitest`.
- `requirements/dev.txt`: one branch bumps `black`, `pytest` and `ruff`, the
  other bumps `black` (further), `mypy`, `pytest` (less far) and
  `pytest-cov`.

The files are laid out as `base/<path>`, `ours/<path>` and `theirs/<path>`;
`expected/<path>` is Yonk's result. Yonk picks the structured merge from the
file's path in the repo (git's `%P`, the last argument of `yonk merge`), so
the path matters here.

Run it from this folder:

```bash
git merge-file -p -L ours -L base -L theirs ours/package.json base/package.json theirs/package.json
yonk merge -o merged.json base/package.json ours/package.json theirs/package.json package.json
git merge-file -p -L ours -L base -L theirs ours/requirements/dev.txt base/requirements/dev.txt theirs/requirements/dev.txt
yonk merge -o merged.txt base/requirements/dev.txt ours/requirements/dev.txt theirs/requirements/dev.txt requirements/dev.txt
```

## Git: 2 conflicts

`git merge-file` exits 1 on each file. On `package.json`:

```json
{
  "name": "shop-api",
  "version": "1.4.0",
  "private": true,
  "scripts": {
    "build": "tsc -p .",
    "test": "vitest run"
  },
  "dependencies": {
<<<<<<< ours
    "express": "^4.19.2",
    "pg": "^8.11.5",
    "zod": "^3.22.4"
  },
  "devDependencies": {
    "typescript": "^5.4.5",
    "vitest": "^1.2.0"
=======
    "express": "^4.21.1",
    "pg": "^8.11.3",
    "zod": "^3.23.8"
  },
  "devDependencies": {
    "typescript": "^5.3.3",
    "vitest": "^1.6.0"
>>>>>>> theirs
  }
}
```

On `requirements/dev.txt`:

```text
<<<<<<< ours
black==24.3.0
mypy==1.8.0
pytest==8.1.1
pytest-cov==4.1.0
ruff==0.3.4
=======
black==24.4.2
mypy==1.10.0
pytest==8.0.2
pytest-cov==5.0.0
ruff==0.1.14
>>>>>>> theirs
```

## Yonk: clean

`yonk merge` exits 0 on both files and writes `expected/package.json`:

```json
{
  "name": "shop-api",
  "version": "1.4.0",
  "private": true,
  "scripts": {
    "build": "tsc -p .",
    "test": "vitest run"
  },
  "dependencies": {
    "express": "^4.21.1",
    "pg": "^8.11.5",
    "zod": "^3.23.8"
  },
  "devDependencies": {
    "typescript": "^5.4.5",
    "vitest": "^1.6.0"
  }
}
```

and `expected/requirements/dev.txt`:

```text
black==24.4.2
mypy==1.10.0
pytest==8.1.1
pytest-cov==5.0.0
ruff==0.3.4
```

Yonk merges `package.json` key by key: a dependency bumped on one side takes
that side's version. Where both sides bumped the same dependency (`express`)
to two different versions, it keeps the higher one, the version a person
picks in almost every such merge. The same goes for the `==` pins in
`requirements/dev.txt` (`black`, `pytest`), compared as PEP 440 versions.
A downgrade on either side, two different operators (`^` against `~`), or a
version that does not parse stays a conflict for a person to decide.

`bash ../run.sh` runs every example and prints the conflict counts side by side.
