#!/usr/bin/env python3
"""
Empirical Adversarial Stress Harness for OmniMusicCLI & CLI <-> MCP Symmetry
"""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid

HOST = os.environ.get("OMNI_HOST", "127.0.0.1")
PORT = int(os.environ.get("OMNI_PORT", "37711"))
HTTP_BASE = f"http://{HOST}:{PORT}"
EPHEMERAL_SESSION_ID = f"omni-cli-test-{int(time.time())}"
_ISOLATED_CLI_HOME: str | None = None

PASSED = 0
FAILED = 0
RESULTS = []


def find_server_token() -> str | None:
    env_tok = (
        os.environ.get("OMNI_SERVER_TOKEN")
        or os.environ.get("OMNI_TOKEN")
        or os.environ.get("OMNIMUSIC_TOKEN")
        or ""
    ).strip()
    if env_tok:
        return env_tok

    candidates = []
    if os.environ.get("XDG_DATA_HOME"):
        candidates.append(
            os.path.join(os.environ["XDG_DATA_HOME"], "com.omnimusic.desktop", "server_token")
        )
    candidates.extend([
        os.path.expanduser("~/Library/Application Support/com.omnimusic.desktop/server_token"),
        os.path.expanduser("~/.local/share/com.omnimusic.desktop/server_token"),
        os.path.expanduser("~/AppData/Roaming/com.omnimusic.desktop/server_token"),
    ])
    for p in candidates:
        if os.path.exists(p):
            try:
                with open(p, "r", encoding="utf-8") as f:
                    tok = f.read().strip()
                    if tok:
                        return tok
            except Exception:
                pass
    return None


def cli_env() -> dict[str, str]:
    global _ISOLATED_CLI_HOME
    env = os.environ.copy()
    real_cargo_bin = os.path.expanduser("~/.cargo/bin")
    if real_cargo_bin not in env.get("PATH", ""):
        env["PATH"] = f"{real_cargo_bin}:{env.get('PATH', '')}"
    env["OMNI_HOST"] = HOST
    env["OMNI_PORT"] = str(PORT)
    tok = find_server_token()
    if tok:
        env["OMNI_TOKEN"] = tok
        env["OMNIMUSIC_TOKEN"] = tok
    if HOST != "127.0.0.1" or PORT != 37711:
        if _ISOLATED_CLI_HOME is None:
            _ISOLATED_CLI_HOME = tempfile.mkdtemp(prefix="omni_cli_adv_home_")
            cfg_toml = f'host = "{HOST}"\nport = {PORT}\npermission_level = "write"\n'
            for rel in (
                os.path.join("Library", "Application Support", "omnimusic"),
                os.path.join(".config", "omnimusic"),
            ):
                d = os.path.join(_ISOLATED_CLI_HOME, rel)
                os.makedirs(d, exist_ok=True)
                with open(os.path.join(d, "config.toml"), "w", encoding="utf-8") as f:
                    f.write(cfg_toml)
        env["HOME"] = _ISOLATED_CLI_HOME
    return env


def report(name, success, details=""):
    global PASSED, FAILED
    if success:
        PASSED += 1
        status = "PASS"
    else:
        FAILED += 1
        status = "FAIL"
    RESULTS.append((name, status, details))
    print(f"[{status}] {name} - {details}")


def run_cmd(cmd_list, timeout=10):
    try:
        res = subprocess.run(
            cmd_list,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=cli_env(),
        )
        return res.returncode, res.stdout, res.stderr
    except subprocess.TimeoutExpired:
        return -1, "", "TIMEOUT"


def graphql_call(query: str, variables: dict | None = None, is_mutation: bool = False):
    tok = find_server_token()
    if not tok:
        return None
    body: dict = {"query": query}
    if variables is not None:
        body["variables"] = variables
    headers = {
        "Authorization": f"Bearer {tok}",
        "Content-Type": "application/json",
        "Accept": "application/graphql-response+json, application/json",
    }
    if is_mutation:
        headers["Idempotency-Key"] = str(uuid.uuid4())
    req = urllib.request.Request(
        f"{HTTP_BASE}/graphql",
        data=json.dumps(body).encode("utf-8"),
        headers=headers,
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=5) as resp:
        raw = resp.read().decode("utf-8")
        return json.loads(raw) if raw else None


def snapshot_initial_playback_state():
    try:
        env = graphql_call(
            "query { res: getPlaybackState { device_id device_name track { id title artist album duration duration_seconds cover cover_url rawCoverUrl file_path source source_type video_id youtube_id bpm genre year track_number play_count is_favorite lyrics eq_gains } position_seconds duration_seconds is_playing volume shuffle repeat_mode updated_at updated_at_ms queue { id title artist album duration duration_seconds cover cover_url rawCoverUrl file_path source source_type video_id youtube_id bpm genre year track_number play_count is_favorite lyrics eq_gains } } }"
        )
        return (env or {}).get("data", {}).get("res")
    except Exception as e:
        print(f"[*] Warning: could not snapshot raw get_playback_state: {e}")
        return None


def _coerce_playback_snapshot(snapshot: dict) -> dict:
    snap = dict(snapshot)
    def _coerce_track(t):
        if not isinstance(t, dict):
            return t
        out = dict(t)
        out.pop("path", None)
        if isinstance(out.get("duration"), (int, float)):
            out.setdefault("duration_seconds", out["duration"])
            out["duration"] = str(out["duration"])
        return out
    if isinstance(snap.get("track"), dict):
        snap["track"] = _coerce_track(snap["track"])
    if isinstance(snap.get("queue"), list):
        snap["queue"] = [_coerce_track(x) for x in snap["queue"]]
    return snap


def restore_playback_snapshot(snapshot):
    try:
        if snapshot is not None:
            graphql_call(
                "mutation($s: sync_PlaybackSnapshotInput) { res: publishPlaybackState(snapshot: $s) { ok } }",
                {"s": _coerce_playback_snapshot(snapshot)},
                is_mutation=True,
            )
            if not snapshot.get("is_playing", False):
                graphql_call(
                    'mutation { res: sendRemoteCommand(command: "pause") { ok } }',
                    is_mutation=True,
                )
        else:
            graphql_call(
                "mutation($s: sync_PlaybackSnapshotInput) { res: publishPlaybackState(snapshot: $s) { ok } }",
                {
                    "s": {
                        "device_id": "restored-idle",
                        "device_name": "Idle",
                        "track": None,
                        "is_playing": False,
                        "position_seconds": 0,
                        "duration_seconds": 0,
                        "volume": 80,
                        "shuffle": False,
                        "repeat_mode": "none",
                    }
                },
                is_mutation=True,
            )
            graphql_call(
                'mutation { res: sendRemoteCommand(command: "pause") { ok } }',
                is_mutation=True,
            )
    except Exception as e:
        print(f"[*] Warning: could not restore playback snapshot over GAP GraphQL: {e}")


def ensure_fresh_playback_snapshot():
    try:
        graphql_call(
            "mutation($s: sync_PlaybackSnapshotInput) { res: publishPlaybackState(snapshot: $s) { ok } }",
            {
                "s": {
                    "device_id": "test-device",
                    "device_name": "Test Device",
                    "is_playing": False,
                    "position_seconds": 12,
                    "duration_seconds": 162,
                    "volume": 80,
                    "shuffle": False,
                    "repeat_mode": "none",
                    "track": {
                        "id": "t1",
                        "title": "Kings & Queens",
                        "artist": "Ava Max",
                        "album": "Heaven & Hell",
                        "duration": "162",
                        "duration_seconds": 162,
                        "file_path": "/path/1.mp3",
                    },
                }
            },
            is_mutation=True,
        )
    except Exception:
        pass


def test_position_independence():
    print("\n=== Challenge 1: Position Independence of --json ===")

    test_cases = [
        ("doctor_before", ["omnimusic", "--json", "doctor"]),
        ("doctor_after", ["omnimusic", "doctor", "--json"]),
        ("playback_status_after", ["omnimusic", "playback", "status", "--json"]),
        ("playback_status_before", ["omnimusic", "--json", "playback", "status"]),
        ("playback_status_mid", ["omnimusic", "playback", "--json", "status"]),
        ("playback_history_after", ["omnimusic", "playback", "history", "--json"]),
        ("playback_history_before", ["omnimusic", "--json", "playback", "history"]),
        ("playback_history_mid", ["omnimusic", "playback", "--json", "history"]),
        ("search_after", ["omnimusic", "search", "Chill", "--source", "local", "--json"]),
        ("search_before", ["omnimusic", "--json", "search", "Chill", "--source", "local"]),
        ("search_mid", ["omnimusic", "search", "--json", "Chill", "--source", "local"]),
        ("spaces_focus_after", ["omnimusic", "spaces", "focus", "--json"]),
        ("spaces_focus_before", ["omnimusic", "--json", "spaces", "focus"]),
        ("spaces_focus_mid", ["omnimusic", "spaces", "--json", "focus"]),
        ("spaces_dailymix_after", ["omnimusic", "spaces", "daily-mix", "--json"]),
        ("spaces_dailymix_before", ["omnimusic", "--json", "spaces", "daily-mix"]),
        ("playlists_list_after", ["omnimusic", "playlists", "list", "--json"]),
        ("playlists_list_before", ["omnimusic", "--json", "playlists", "list"]),
        ("sessions_list_after", ["omnimusic", "sessions", "list", "--json"]),
        ("sessions_list_before", ["omnimusic", "--json", "sessions", "list"]),
        ("memories_list_after", ["omnimusic", "memories", "list", "--json"]),
        ("memories_list_before", ["omnimusic", "--json", "memories", "list"]),
        ("trajectory_after", ["omnimusic", "trajectory", "--limit", "5", "--json"]),
        ("trajectory_before", ["omnimusic", "--json", "trajectory", "--limit", "5"]),
        ("trajectory_mid", ["omnimusic", "trajectory", "--json", "--limit", "5"]),
    ]

    for label, cmd in test_cases:
        rc, out, err = run_cmd(cmd)
        if rc != 0:
            report(f"position_indep_{label}", False, f"exit code {rc}, err: {err}")
            continue
        try:
            parsed = json.loads(out)
            if parsed.get("ok") is True:
                report(f"position_indep_{label}", True, "valid JSON with ok: true")
            else:
                report(f"position_indep_{label}", False, f"ok != true: {parsed}")
        except Exception as e:
            report(f"position_indep_{label}", False, f"JSON parse error: {e}, raw: {out[:100]}")


def test_structured_error_output():
    print("\n=== Challenge 2: Structured Error Output & Exit Codes ===")

    # 1. Failed pairing command
    cmd1 = ["omnimusic", "pair", "--host", HOST, "--code", "99999999", "--json"]
    rc, out, err = run_cmd(cmd1)
    if rc == 1:
        try:
            parsed = json.loads(out)
            if parsed.get("ok") is False and "error" in parsed:
                report("error_handling_pair_flag_after", True, f"code 1, clean JSON: {parsed['error']}")
            else:
                report("error_handling_pair_flag_after", False, f"Unexpected body: {out}")
        except Exception as e:
            report("error_handling_pair_flag_after", False, f"JSON parse error on error output: {e}, raw: {out}")
    else:
        report("error_handling_pair_flag_after", False, f"Expected rc 1, got {rc}")

    # 2. Failed pairing with flag before
    cmd2 = ["omnimusic", "--json", "pair", "--host", HOST, "--code", "99999999"]
    rc, out, err = run_cmd(cmd2)
    if rc == 1:
        try:
            parsed = json.loads(out)
            if parsed.get("ok") is False and "error" in parsed:
                report("error_handling_pair_flag_before", True, f"code 1, clean JSON: {parsed['error']}")
            else:
                report("error_handling_pair_flag_before", False, f"Unexpected body: {out}")
        except Exception as e:
            report("error_handling_pair_flag_before", False, f"JSON parse error: {e}")
    else:
        report("error_handling_pair_flag_before", False, f"Expected rc 1, got {rc}")

    # 3. Invalid subcommand
    cmd3 = ["omnimusic", "unrecognized_subcommand_test", "--json"]
    rc, out, err = run_cmd(cmd3)
    if rc == 2 and ("unrecognized subcommand" in err or "unrecognized subcommand" in out):
        report("error_handling_invalid_subcommand", True, "Clap rejected with exit code 2 as standard CLI syntax validation")
    else:
        report("error_handling_invalid_subcommand", False, f"rc: {rc}, out: {out}, err: {err}")


def test_subcommand_suite_coverage():
    print(f"\n=== Challenge 3: Subcommand Suite Coverage on {HOST}:{PORT} ===")

    suite = [
        ("doctor", ["omnimusic", "doctor", "--json"], lambda d: "health" in d and "commandProbe" in d),
        ("playback status", ["omnimusic", "playback", "status", "--json"], lambda d: "is_playing" in d and "volume" in d),
        ("playback history", ["omnimusic", "playback", "history", "--json"], lambda d: isinstance(d, list)),
        ("search local", ["omnimusic", "search", "Chill", "--source", "local", "--json"], lambda d: isinstance(d, list)),
        ("spaces focus", ["omnimusic", "spaces", "focus", "--json"], lambda d: isinstance(d, list)),
        ("spaces daily-mix", ["omnimusic", "spaces", "daily-mix", "--json"], lambda d: isinstance(d, list)),
        ("playlists list", ["omnimusic", "playlists", "list", "--json"], lambda d: isinstance(d, list)),
        (
            "sessions list",
            ["omnimusic", "sessions", "list", "--json"],
            lambda d: isinstance(d, list) and not any(s.get("id") == EPHEMERAL_SESSION_ID for s in d),
        ),
        ("memories list", ["omnimusic", "memories", "list", "--json"], lambda d: isinstance(d, list)),
        ("trajectory limit 5", ["omnimusic", "trajectory", "--limit", "5", "--json"], lambda d: isinstance(d, list) and len(d) <= 5),
    ]

    for name, cmd, validator in suite:
        rc, out, err = run_cmd(cmd)
        if rc != 0:
            report(f"subcommand_{name}", False, f"rc {rc}, err: {err}")
            continue
        try:
            parsed = json.loads(out)
            if parsed.get("ok") is not True:
                report(f"subcommand_{name}", False, f"ok is not True: {parsed}")
                continue
            data = parsed.get("data")
            if validator(data):
                report(f"subcommand_{name}", True, "passed payload validation")
            else:
                report(f"subcommand_{name}", False, f"validator failed on data: {str(data)[:100]}")
        except Exception as e:
            report(f"subcommand_{name}", False, f"JSON parse error: {e}")

    # Test dynamic memory lifecycle (add -> list -> delete -> list) to verify write ops symmetry
    print("\n--- Subcommand Write Operation Lifecycle (Memories) ---")
    test_content = f"Adversarial verification memory {int(time.time())}"
    rc, out, err = run_cmd(["omnimusic", "memories", "add", test_content, "--json"])
    if rc == 0:
        report("memories_add", True, "Successfully added memory via CLI")
    else:
        report("memories_add", False, f"rc {rc}, err: {err}")

    # Verify presence in list
    rc, out, err = run_cmd(["omnimusic", "memories", "list", "--json"])
    added_id = None
    if rc == 0:
        data = json.loads(out).get("data", [])
        for m in data:
            if m.get("content") == test_content:
                added_id = m.get("id")
                break
        if added_id:
            report("memories_verify_added", True, f"Found memory with id: {added_id}")
            rc_del, out_del, err_del = run_cmd(["omnimusic", "memories", "delete", added_id, "--json"])
            if rc_del == 0:
                report("memories_delete", True, f"Deleted memory {added_id}")
            else:
                report("memories_delete", False, f"Delete failed: {err_del}")
        else:
            report("memories_verify_added", False, "Added memory not found in list")
    else:
        report("memories_verify_added", False, f"List failed: {err}")


def test_event_streaming_limit_and_filter():
    print("\n=== Challenge 4: Event Streaming Limit & Filter ===")

    ensure_fresh_playback_snapshot()
    # Test limit = 1
    p = subprocess.Popen(
        ["omnimusic", "events", "--limit", "1", "--json"],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=cli_env(),
    )
    time.sleep(0.5)
    subprocess.run(
        ["omnimusic", "playback", "shuffle-toggle", "--json"],
        capture_output=True,
        text=True,
        env=cli_env(),
    )
    try:
        stdout, stderr = p.communicate(timeout=6)
        if p.returncode == 0:
            lines = [l.strip() for l in stdout.splitlines() if l.strip()]
            if len(lines) == 1 and json.loads(lines[0]).get("ok") is True:
                report("events_limit_1", True, f"Terminated cleanly after 1 event: {lines[0][:80]}...")
            else:
                report("events_limit_1", False, f"Expected 1 event, got {len(lines)}: {stdout[:100]}")
        else:
            report("events_limit_1", False, f"Process exited with rc {p.returncode}, err: {stderr}")
    except subprocess.TimeoutExpired:
        p.kill()
        report("events_limit_1", False, "Process hung and exceeded timeout")

    ensure_fresh_playback_snapshot()
    subprocess.run(
        ["omnimusic", "playback", "shuffle-toggle", "--json"],
        capture_output=True,
        text=True,
        env=cli_env(),
    )
    # Test limit = 2 with filter
    p = subprocess.Popen(
        ["omnimusic", "events", "--limit", "2", "--filter", "playback-remote-command", "--json"],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=cli_env(),
    )
    time.sleep(0.5)
    subprocess.run(
        ["omnimusic", "playback", "shuffle-toggle", "--json"],
        capture_output=True,
        text=True,
        env=cli_env(),
    )
    time.sleep(0.3)
    subprocess.run(
        ["omnimusic", "playback", "shuffle-toggle", "--json"],
        capture_output=True,
        text=True,
        env=cli_env(),
    )
    try:
        stdout, stderr = p.communicate(timeout=6)
        if p.returncode == 0:
            lines = [l.strip() for l in stdout.splitlines() if l.strip()]
            if len(lines) == 2 and all(json.loads(l).get("ok") is True for l in lines):
                report("events_limit_2_with_filter", True, "Terminated cleanly after 2 filtered events")
            else:
                report("events_limit_2_with_filter", False, f"Expected 2 lines, got {len(lines)}")
        else:
            report("events_limit_2_with_filter", False, f"rc {p.returncode}, err: {stderr}")
    except subprocess.TimeoutExpired:
        p.kill()
        report("events_limit_2_with_filter", False, "Process hung and exceeded timeout")


def test_mcp_symmetry():
    print("\n=== Challenge 5: MCP Protocol & Symmetry Verification ===")

    p = subprocess.Popen(
        ["omnimusic", "mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=cli_env(),
    )

    def rpc_call(req):
        p.stdin.write(json.dumps(req) + "\n")
        p.stdin.flush()
        line = p.stdout.readline()
        return json.loads(line)

    try:
        # 1. Initialize
        init_res = rpc_call({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "clientInfo": {"name": "test", "version": "1.0"}},
        })
        if init_res.get("result", {}).get("serverInfo", {}).get("name") == "omnimusic-mcp":
            report("mcp_initialize", True, "MCP handshake succeeded (server: omnimusic-mcp)")
        else:
            report("mcp_initialize", False, f"Unexpected init: {init_res}")

        # 2. tools/list
        tools_res = rpc_call({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {},
        })
        tools = tools_res.get("result", {}).get("tools", [])
        tool_names = {t["name"] for t in tools}
        expected_15 = {
            "omnimusic_chat",
            "omnimusic_playback",
            "omnimusic_queue",
            "omnimusic_library",
            "omnimusic_search",
            "omnimusic_analyze_track",
            "omnimusic_spaces",
            "omnimusic_playlists",
            "omnimusic_trajectory",
            "omnimusic_sessions",
            "omnimusic_memories",
            "omnimusic_download",
            "omnimusic_lyrics",
            "omnimusic_eq",
            "omnimusic_rooms",
        }
        if tool_names == expected_15:
            report("mcp_15_tools_catalog", True, f"All 15 MCP tools verified: {sorted(list(tool_names))}")
        else:
            report("mcp_15_tools_catalog", False, f"Mismatch. Got {tool_names}, expected {expected_15}")

        # 3. Call tool: omnimusic_playback status
        tool_call_res = rpc_call({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "omnimusic_playback",
                "arguments": {"action": "status"},
            },
        })
        mcp_content = tool_call_res.get("result", {}).get("content", [])
        if mcp_content and "is_playing" in mcp_content[0].get("text", ""):
            report("mcp_call_playback_status", True, "MCP playback status returned valid state")
        else:
            report("mcp_call_playback_status", False, f"Unexpected mcp response: {tool_call_res}")

        # 4. Call tool: omnimusic_spaces focus (empty libraries return `[]`, which is valid)
        spaces_res = rpc_call({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "omnimusic_spaces",
                "arguments": {"space": "focus"},
            },
        })
        sp_content = spaces_res.get("result", {}).get("content", [])
        if sp_content and "text" in sp_content[0]:
            try:
                parsed_tracks = json.loads(sp_content[0]["text"])
                if isinstance(parsed_tracks, list):
                    report("mcp_call_spaces_focus", True, f"MCP spaces focus returned valid track list (len={len(parsed_tracks)})")
                else:
                    report("mcp_call_spaces_focus", False, f"Expected JSON list, got: {type(parsed_tracks).__name__}")
            except Exception as e:
                report("mcp_call_spaces_focus", False, f"Invalid JSON in MCP spaces response: {e}")
        else:
            report("mcp_call_spaces_focus", False, f"Unexpected spaces response: {spaces_res}")

    finally:
        p.terminate()
        p.wait()


def test_skill_quad_sync_and_validation():
    print("\n=== Challenge 6: SKILL.md SHA-256 Quad-Sync & Validation ===")

    paths = [
        os.path.expanduser("~/Documents/OmniUltraAgent_Kit/tools/OmniMusicCLI/SKILL.md"),
        os.path.expanduser("~/Documents/OmniUltraAgent_Kit/templates/omni-server-skill/tools/OmniMusicCLI/SKILL.md"),
        os.path.expanduser("~/.config/_tools_/OmniMusicCLI/SKILL.md"),
        os.path.expanduser("~/.gemini/config/skills/omni-server/tools/OmniMusicCLI/SKILL.md"),
    ]

    hashes = {}
    for p in paths:
        if not os.path.exists(p):
            report("skill_quad_sync", False, f"File does not exist: {p}")
            return
        with open(p, "rb") as f:
            h = hashlib.sha256(f.read()).hexdigest()
            hashes[p] = h

    unique_hashes = set(hashes.values())
    if len(unique_hashes) == 1:
        common_hash = unique_hashes.pop()
        report("skill_quad_sync", True, f"All 4 copies identical: SHA-256 = {common_hash}")
    else:
        report("skill_quad_sync", False, f"Hash divergence detected: {hashes}")

    rc, out, err = run_cmd(["omni", "skill", "validate", paths[0]], timeout=15)
    if rc == 0 and "Grade: A" in out and "Security: PASS" in out:
        report("omni_skill_validate", True, "Validated Grade A, 0 security findings")
    else:
        report("omni_skill_validate", False, f"Validation failed rc {rc}, out: {out}, err: {err}")


def test_native_gap_protocol():
    print("\n=== Challenge 7: Native GAP 0.1.0-rc.1 CLI & MCP --gap Meta-Tools ===")

    # 1. gap status
    rc, out, err = run_cmd(["omnimusic", "gap", "status", "--json"])
    if rc == 0:
        d = json.loads(out).get("data", {})
        readyz = d.get("readyz", {})
        card = d.get("agentCard", {})
        if (
            readyz.get("status") == "ready"
            and readyz.get("branches") == 7
            and card.get("name") == "Omni Music AI Librarian"
        ):
            report("gap_status", True, "readyz=ready, branches=7, agentCard verified")
        else:
            report("gap_status", False, f"Unexpected status payload: {d}")
    else:
        report("gap_status", False, f"rc {rc}, err: {err}")

    # 2. gap search
    rc, out, err = run_cmd(["omnimusic", "gap", "search", "create playlist", "--limit", "3", "--json"])
    if rc == 0:
        parsed = json.loads(out)
        if parsed.get("ok") is True and "__search" in json.dumps(parsed.get("data", {})):
            report("gap_search", True, "gap_search returned __search envelope via POST /mcp")
        else:
            report("gap_search", False, f"Unexpected search response: {out[:160]}")
    else:
        report("gap_search", False, f"rc {rc}, err: {err}")

    # 3. gap describe
    rc, out, err = run_cmd(["omnimusic", "gap", "describe", "--overview", "--operations", "--json"])
    if rc == 0 and json.loads(out).get("ok") is True:
        report("gap_describe", True, "gap_describe returned schema overview & operations")
    else:
        report("gap_describe", False, f"rc {rc}, out: {out[:120]}, err: {err}")

    # 4. gap query (multi-field aliased GAP-QL)
    rc, out, err = run_cmd(
        ["omnimusic", "gap", "query", "{ auth: getAuthInfo { permission is_guest } genres: getGenres }", "--json"]
    )
    if rc == 0:
        d = json.loads(out).get("data", {}).get("data", {})
        if d.get("auth", {}).get("permission") == "write" and isinstance(d.get("genres"), list):
            report("gap_query_batch", True, "Multi-field GAP-QL query returned permission=write + genres list")
        else:
            report("gap_query_batch", False, f"Unexpected query payload: {out[:180]}")
    else:
        report("gap_query_batch", False, f"rc {rc}, err: {err}")

    # 5. gap mutate --dry-run
    rc, out, err = run_cmd([
        "omnimusic",
        "gap",
        "mutate",
        'mutation { sendRemoteCommand(command: "pause") { ok } }',
        "--dry-run",
        "--json",
    ])
    if rc == 0:
        d = json.loads(out).get("data", {}).get("data", {})
        if d.get("sendRemoteCommand", {}).get("wouldSend") is True:
            report("gap_mutate_dry_run", True, "@dryRun mutation verified via Idempotency-Key + POST /graphql")
        else:
            report("gap_mutate_dry_run", False, f"Unexpected mutate dry_run output: {out[:180]}")
    else:
        report("gap_mutate_dry_run", False, f"rc {rc}, err: {err}")

    # 6. gap task list
    rc, out, err = run_cmd(["omnimusic", "gap", "task", "list", "--limit", "5", "--json"])
    if rc == 0 and json.loads(out).get("ok") is True:
        report("gap_task_list", True, "gap_task list executed cleanly via POST /mcp")
    else:
        report("gap_task_list", False, f"rc {rc}, out: {out[:120]}, err: {err}")

    # 7. omnimusic mcp --gap (5 meta-tools stdio bridge)
    p = subprocess.Popen(
        ["omnimusic", "mcp", "--gap"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=cli_env(),
    )
    try:
        def gap_rpc(req):
            p.stdin.write(json.dumps(req) + "\n")
            p.stdin.flush()
            return json.loads(p.stdout.readline())

        init_res = gap_rpc({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05"},
        })
        tools_res = gap_rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        q_res = gap_rpc({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "gap_query", "arguments": {"query": "{ getAuthInfo { permission is_guest } }"}},
        })
        srv_name = init_res.get("result", {}).get("serverInfo", {}).get("name")
        meta_names = {t["name"] for t in tools_res.get("result", {}).get("tools", [])}
        expected_meta = {"gap_search", "gap_describe", "gap_query", "gap_mutate", "gap_task"}
        q_perm = q_res.get("result", {}).get("structuredContent", {}).get("data", {}).get("getAuthInfo", {}).get("permission")
        if srv_name == "omni-music-gap-mcp" and meta_names == expected_meta and q_perm == "write":
            report("mcp_gap_mode_5_tools", True, "omnimusic mcp --gap verified 5 meta-tools & live gap_query")
        else:
            report("mcp_gap_mode_5_tools", False, f"srv={srv_name}, tools={meta_names}, q_perm={q_perm}")
    finally:
        p.terminate()
        p.wait()

    # 8. INV-20 A2A & GraphQL hop=9 limit enforcement -> HTTP 508 GAP_HOP_LIMIT
    token = find_server_token() or ""
    a2a_status = None
    a2a_body = ""
    try:
        req = urllib.request.Request(
            f"{HTTP_BASE}/message:send",
            data=json.dumps({
                "message": {
                    "messageId": "cli-adv-hop-9",
                    "role": "ROLE_USER",
                    "parts": [{"text": "search music tracks"}],
                    "metadata": {
                        "https://gap-protocol.org/ext/trace/v1": {
                            "hop": 9,
                            "path": ["n1", "n2", "n3", "n4", "n5", "n6", "n7", "n8", "n9"],
                        }
                    },
                }
            }).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "Authorization": f"Bearer {token}",
                "A2A-Version": "1.0",
            },
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=10) as resp:
            a2a_status = resp.status
            a2a_body = resp.read().decode("utf-8")
    except urllib.error.HTTPError as he:
        a2a_status = he.code
        a2a_body = he.read().decode("utf-8")

    gql_status = None
    gql_body = ""
    try:
        req = urllib.request.Request(
            f"{HTTP_BASE}/graphql",
            data=json.dumps({"query": "{ getAuthInfo { permission is_guest } }"}).encode("utf-8"),
            headers={
                "Content-Type": "application/json",
                "Authorization": f"Bearer {token}",
                "x-gap-hop": "9",
            },
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=10) as resp:
            gql_status = resp.status
            gql_body = resp.read().decode("utf-8")
    except urllib.error.HTTPError as he:
        gql_status = he.code
        gql_body = he.read().decode("utf-8")

    if (
        a2a_status == 508
        and "GAP_HOP_LIMIT" in a2a_body
        and gql_status == 508
        and "GAP_HOP_LIMIT" in gql_body
    ):
        report(
            "gap_a2a_inv20_max_hop",
            True,
            "POST /message:send & POST /graphql aborted hop=9 with HTTP 508 GAP_HOP_LIMIT",
        )
    else:
        report(
            "gap_a2a_inv20_max_hop",
            False,
            f"a2a=({a2a_status}, {a2a_body[:120]}), gql=({gql_status}, {gql_body[:120]})",
        )

    # 9. Verify purged legacy REST/SSE/AG-UI routes return 404 JSON
    dead_ok = True
    dead_notes = []
    for method, dead_path in (
        ("POST", "/api/command/get_tracks"),
        ("GET", "/api/events"),
        ("POST", "/api/ag-ui/chat"),
    ):
        req = urllib.request.Request(
            f"{HTTP_BASE}{dead_path}",
            data=(b"{}" if method == "POST" else None),
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {token}"},
            method=method,
        )
        try:
            with urllib.request.urlopen(req, timeout=5) as resp:
                dead_ok = False
                dead_notes.append(f"{method} {dead_path} -> {resp.status}")
        except urllib.error.HTTPError as he:
            ct = he.headers.get("Content-Type", "")
            if he.code != 404 or "application/json" not in ct.lower():
                dead_ok = False
                dead_notes.append(f"{method} {dead_path} -> {he.code} ({ct})")
    if dead_ok:
        report(
            "gap_purged_legacy_routes_404_json",
            True,
            "POST /api/command/*, GET /api/events, POST /api/ag-ui/chat all return 404 JSON",
        )
    else:
        report("gap_purged_legacy_routes_404_json", False, "; ".join(dead_notes))


def main():
    print("=" * 60)
    print(f"STARTING OMNIMUSIC EMPIRICAL ADVERSARIAL STRESS TEST ({HTTP_BASE})")
    print("=" * 60)

    # Snapshot full original get_playback_state BEFORE seeding test snapshot
    initial_snapshot = snapshot_initial_playback_state()

    initial_status = None
    try:
        rc, out, _ = run_cmd(["omnimusic", "playback", "status", "--json"])
        if rc == 0:
            parsed = json.loads(out)
            if parsed.get("ok"):
                initial_status = parsed.get("data")
    except Exception as e:
        print(f"[*] Warning: could not snapshot CLI playback status: {e}")

    ensure_fresh_playback_snapshot()

    try:
        test_position_independence()
        test_structured_error_output()
        test_subcommand_suite_coverage()
        test_event_streaming_limit_and_filter()
        test_mcp_symmetry()
        test_native_gap_protocol()
        test_skill_quad_sync_and_validation()
    finally:
        # 1. Restore full initial get_playback_state snapshot (never leaving fake "Kings & Queens")
        restore_playback_snapshot(initial_snapshot)

        # 2. Restore shuffle / pause flags if needed (never send audible play)
        try:
            if initial_status:
                rc, out, _ = run_cmd(["omnimusic", "playback", "status", "--json"])
                if rc == 0:
                    cur = json.loads(out).get("data", {})
                    if "shuffle" in cur and "shuffle" in initial_status:
                        if cur["shuffle"] != initial_status["shuffle"]:
                            run_cmd(["omnimusic", "playback", "shuffle-toggle", "--json"])
                    if cur.get("is_playing") and not initial_status.get("is_playing"):
                        run_cmd(["omnimusic", "playback", "pause", "--json"])
        except Exception as e:
            print(f"[*] Warning: error restoring playback flags in CLI tests: {e}")

        # 3. Delete ONLY our ephemeral session ID (never omni-a2a-default-session)
        try:
            run_cmd(["omnimusic", "sessions", "delete", EPHEMERAL_SESSION_ID, "--json"])
        except Exception:
            pass

    print("\n" + "=" * 60)
    print(f"TEST SUMMARY: TOTAL={PASSED + FAILED}, PASSED={PASSED}, FAILED={FAILED}")
    print("=" * 60)

    if FAILED > 0:
        print("\nFAILURES:")
        for name, status, details in RESULTS:
            if status == "FAIL":
                print(f"  - {name}: {details}")
        sys.exit(1)
    else:
        print("\nALL ADVERSARIAL CHALLENGES PASSED EMPIRICALLY!")
        sys.exit(0)


if __name__ == "__main__":
    main()
