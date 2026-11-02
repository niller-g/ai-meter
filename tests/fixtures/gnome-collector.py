#!/usr/bin/python3
"""Synthetic collector for the isolated GNOME integration test; never uses credentials."""
import json
import os
import sys
import time
from pathlib import Path

provider = sys.argv[2]
directory = Path(os.environ["AI_METER_TEST_DIR"])
mode = json.loads((directory / "state.json").read_text()).get(provider, "success")
with (directory / "attempts.jsonl").open("a") as stream:
    stream.write(json.dumps({"provider": provider, "mode": mode, "pid": os.getpid()}) + "\n")
if mode == "hang":
    time.sleep(120)

now = int(time.time())
windows = {}
error = None
if mode in ("network", "rate_limited"):
    error = {
        "code": mode,
        "message": "Fixture connection unavailable." if mode == "network" else "Fixture rate limit.",
        "retry_after": 180 if mode == "rate_limited" else None,
    }
elif provider == "claude":
    windows = {
        "five_hour": {"remaining_percent": 82, "resets_at": now + 8100},
        "weekly": {"remaining_percent": 64, "resets_at": now + 273600},
    }
else:
    windows = {"weekly": {"remaining_percent": 71, "resets_at": now + 435600}}

print(json.dumps({"provider": provider, "fetched_at": now, "windows": windows, "error": error}))
