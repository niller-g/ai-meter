#!/usr/bin/env bash
set -euo pipefail

project_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
for program in gnome-shell-test-tool dbus-run-session zip python3 timeout; do
    command -v "$program" >/dev/null || { printf 'Required program missing: %s\n' "$program" >&2; exit 1; }
done
mkdir -p "$project_dir/target"
test_dir=$(mktemp -d "$project_dir/target/gnome-smoke.XXXXXXXX")
mkdir -p "$test_dir/package/bin" "$test_dir/runtime" "$test_dir/config" "$test_dir/data" "$test_dir/cache"
chmod 700 "$test_dir/runtime"
cp -a "$project_dir/extension/." "$test_dir/package/"
install -m 755 "$project_dir/tests/fixtures/gnome-collector.py" "$test_dir/package/bin/ai-meter"
printf '{"claude":"success","codex":"success"}\n' > "$test_dir/state.json"
printf '<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="720"><rect width="1280" height="720" fill="#202124"/></svg>\n' > "$test_dir/background.svg"
(cd -- "$test_dir/package" && zip -qr "$test_dir/ai-meter@local.shell-extension.zip" .)
printf 'GNOME test artifacts: %s\n' "$test_dir"

timeout --kill-after=10s 60s env -u DISPLAY -u WAYLAND_DISPLAY \
    XDG_RUNTIME_DIR="$test_dir/runtime" XDG_CONFIG_HOME="$test_dir/config" \
    XDG_DATA_HOME="$test_dir/data" XDG_CACHE_HOME="$test_dir/cache" \
    AI_METER_TEST_DIR="$test_dir" SHELL_BACKGROUND_IMAGE="$test_dir/background.svg" \
    LIBGL_ALWAYS_SOFTWARE=1 dbus-run-session -- \
    gnome-shell-test-tool --headless --disable-animations \
    --extension "$test_dir/ai-meter@local.shell-extension.zip" \
    "$project_dir/tests/gnome-smoke.js" > "$test_dir/session.log" 2>&1

python3 - "$test_dir/result.json" <<'PY'
import json,sys
from pathlib import Path
result=json.loads(Path(sys.argv[1]).read_text())
assert result['passed']
print('Passed: ' + '; '.join(result['checks']))
PY
