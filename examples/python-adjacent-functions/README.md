# Python: two agents add functions next to each other, plus imports

Base has two imports and two functions. One agent adds `import json` and `load_config()`, the other adds `import shutil` and `reset_config()`. Both append their function at the end of the file and put their import in sorted order.

Run it from this folder:

```bash
git merge-file -p -L ours -L base -L theirs ours.py base.py theirs.py
yonk merge -o merged.py base.py ours.py theirs.py
```

## Git: 1 conflict

`git merge-file` exits 1 (one conflict) and prints:

```python
import json
import os
import shutil
import sys


def config_dir():
    return os.path.expanduser("~/.app")


def debug(msg):
    print(msg, file=sys.stderr)


<<<<<<< ours
def load_config():
    with open(os.path.join(config_dir(), "config.json")) as f:
        return json.load(f)
=======
def reset_config():
    shutil.rmtree(config_dir(), ignore_errors=True)
>>>>>>> theirs
```

## Yonk: clean

`yonk merge` exits 0 and writes this to `merged.py`:

```python
import json
import os
import shutil
import sys


def config_dir():
    return os.path.expanduser("~/.app")


def debug(msg):
    print(msg, file=sys.stderr)


def load_config():
    with open(os.path.join(config_dir(), "config.json")) as f:
        return json.load(f)


def reset_config():
    shutil.rmtree(config_dir(), ignore_errors=True)
```

Git merges the imports (they land on different lines) but conflicts on the two functions appended at the same spot. Yonk sees two new top-level functions with different names and keeps both.

`bash ../run.sh` runs every example and prints the conflict counts side by side.
