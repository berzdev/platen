"""Logging to stderr. stdout is reserved for the JSON protocol."""

import sys
import time

_T0 = time.monotonic()


def log(msg: str) -> None:
    print(f"[platen-worker {time.monotonic() - _T0:6.2f}s] {msg}", file=sys.stderr, flush=True)
