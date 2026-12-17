"""Shared environment & production-data safety helpers for live Omni Music test harnesses."""

from __future__ import annotations

import os
import sys


def resolve_data_file(filename: str) -> str | None:
    """Resolve a file in OMNI_DATA_DIR first (no prod fallback if OMNI_DATA_DIR is set)."""
    omni_dir = (os.environ.get("OMNI_DATA_DIR") or "").strip()
    if omni_dir:
        candidate = os.path.join(omni_dir, filename)
        return candidate if os.path.exists(candidate) else None

    candidates: list[str] = []
    xdg = (os.environ.get("XDG_DATA_HOME") or "").strip()
    if xdg:
        candidates.append(os.path.join(xdg, "com.omnimusic.desktop", filename))
    candidates.extend(
        [
            os.path.expanduser(f"~/Library/Application Support/com.omnimusic.desktop/{filename}"),
            os.path.expanduser(f"~/.local/share/com.omnimusic.desktop/{filename}"),
            os.path.expanduser(f"~/AppData/Roaming/com.omnimusic.desktop/{filename}"),
        ]
    )
    for path in candidates:
        if os.path.exists(path):
            return path
    return None


def read_token_file(filename: str, env_vars: tuple[str, ...] = ()) -> str | None:
    """Read an auth token from explicit env vars or the resolved data directory."""
    for var in env_vars:
        val = (os.environ.get(var) or "").strip()
        if val:
            return val
    path = resolve_data_file(filename)
    if not path:
        return None
    try:
        with open(path, "r", encoding="utf-8") as f:
            tok = f.read().strip()
            return tok or None
    except OSError:
        return None


def guard_against_prod_target(host: str, port: int, script_name: str) -> None:
    """Abort unless isolated with OMNI_DATA_DIR or explicitly targeting prod."""
    is_loopback = host.strip().lower() in {"127.0.0.1", "localhost", "::1"}
    has_isolated_dir = bool((os.environ.get("OMNI_DATA_DIR") or "").strip())
    allow_prod = os.environ.get("OMNI_ALLOW_PROD_LIVE_TESTS") == "1"
    if is_loopback and int(port) == 37711 and not has_isolated_dir and not allow_prod:
        sys.stderr.write(
            f"[SAFETY ABORT] {script_name} refuses to run against production :37711 "
            "without OMNI_DATA_DIR isolation.\n"
            "  Run `./run_e2e_tests.sh` (which uses an ephemeral OMNI_DATA_DIR on :38711),\n"
            "  or set OMNI_PORT=38711 and OMNI_DATA_DIR=/tmp/omni-test,\n"
            "  or pass OMNI_ALLOW_PROD_LIVE_TESTS=1 if targeting prod intentionally.\n"
        )
        sys.exit(2)
