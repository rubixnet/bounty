"""Map a local Harness's session-start metadata to a Traction Event."""

import argparse
import json
from pathlib import Path
import time
import uuid


def session_start(session_key: uuid.UUID, timestamp_ms: int, cwd: Path) -> dict:
    session_id = f"org.example.local-assistant:{session_key}"
    return {
        "schema_version": 1,
        "event_id": str(uuid.uuid5(uuid.NAMESPACE_URL, f"traction:{session_id}:SESSION_START")),
        "timestamp_ms": timestamp_ms,
        "harness_id": "community",
        "session_id": session_id,
        "event_type": "SESSION_START",
        "cwd": str(cwd.resolve()),
        "network_class": "local_model",
        "attribution_source": "community_adapter",
        "metrics_only": {},
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("session_key", type=uuid.UUID, help="opaque ID from the Harness")
    parser.add_argument("cwd", type=Path, help="the Harness's working folder")
    args = parser.parse_args()
    print(json.dumps(session_start(args.session_key, time.time_ns() // 1_000_000, args.cwd)))
