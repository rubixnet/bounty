"""Print one Traction Event. With no arguments, use a synthetic session and omit the path."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import time
import unicodedata
import uuid


def session_start(session_key: uuid.UUID, timestamp_ms: int, cwd: Path | None = None) -> dict:
    session_id = f"org.example.local-assistant:{session_key}"
    event = {
        "schema_version": 1,
        "event_id": str(uuid.uuid5(uuid.NAMESPACE_URL, f"traction:{session_id}:SESSION_START")),
        "timestamp_ms": timestamp_ms,
        "harness_id": "community",
        "session_id": session_id,
        "event_type": "SESSION_START",
        "network_class": "local_model",
        "attribution_source": "community_adapter",
        "metrics_only": {},
    }
    if cwd is not None:
        folder = cwd.resolve(strict=True)
        path = str(folder)
        if (not folder.is_dir() or len(path.encode("utf-8")) > 4096
                or any(unicodedata.category(char) == "Cc" for char in path)):
            raise ValueError("invalid_cwd")
        event["cwd"] = path
    return event


def preview(args: list[str]) -> bytes:
    if not args:
        key, cwd = uuid.uuid4(), None
    elif len(args) == 2 and args[1]:
        key, cwd = uuid.UUID(args[0]), Path(args[1])
    else:
        raise ValueError("invalid_arguments")
    event = session_start(key, time.time_ns() // 1_000_000, cwd)
    body = json.dumps(event).encode("ascii") + b"\n"
    if len(body) > 16 * 1024:
        raise ValueError("body_too_large")
    return body


if __name__ == "__main__":
    if sys.argv[1:] in (["-h"], ["--help"]):
        print(__doc__, "Usage: community_adapter_example.py [session_key cwd]", sep="\n")
    else:
        try:
            sys.stdout.buffer.write(preview(sys.argv[1:]))
        except (ValueError, OSError, RuntimeError):
            raise SystemExit("Invalid session key or working folder.") from None
