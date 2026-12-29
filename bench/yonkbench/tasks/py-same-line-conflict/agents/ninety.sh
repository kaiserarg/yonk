#!/usr/bin/env bash
# Scripted fake agent: set the timeout to 90 (whatever it is now).
set -euo pipefail
python3 - <<'PY'
import re
src = open("config.py").read()
src = re.sub(r"(def timeout_seconds\(\):\n    return )\d+", r"\g<1>90", src)
open("config.py", "w").write(src)
PY
