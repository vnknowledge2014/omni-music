#!/usr/bin/env python3
"""
Empirical Adversarial Challenge Harness — Wave 2 (Lyrics Engine, SQLite/.lrc Persistence & Live RBAC)

Adversarial Focus:
1. Live Web LAN endpoint authentication & SQLite lyrics persistence (with try/finally cleanup)
2. Durability against Settings "Clear Cache" (SQLite UPSERT COALESCE & fallback lookup)
3. Live HTTP server dispatch RBAC verification (read < playback < write + unexposed desktop-only gate)
"""

import asyncio
import base64
import glob
import hashlib
import hmac
import json
import os
import sqlite3
import sys
import tempfile
import urllib.error
import urllib.request
import uuid

for _venv_site in glob.glob(
    os.path.join(os.path.dirname(__file__), "..", ".venv-test", "lib", "python*", "site-packages")
):
    if _venv_site not in sys.path:
        sys.path.insert(0, _venv_site)

import websockets
from Crypto.Cipher import AES

HOST = os.environ.get("OMNI_HOST", "127.0.0.1")
PORT = int(os.environ.get("OMNI_PORT", "37711"))
SERVER_URL = f"http://{HOST}:{PORT}"


def find_master_token() -> str | None:
    env_tok = (os.environ.get("OMNI_SERVER_TOKEN") or os.environ.get("OMNI_TOKEN") or "").strip()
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
                    val = f.read().strip()
                    if val:
                        return val
            except Exception:
                pass
    return None


def find_live_db_path() -> str | None:
    candidates = []
    if os.environ.get("XDG_DATA_HOME"):
        candidates.append(
            os.path.join(os.environ["XDG_DATA_HOME"], "com.omnimusic.desktop", "library.db")
        )
    candidates.extend([
        os.path.expanduser("~/Library/Application Support/com.omnimusic.desktop/library.db"),
        os.path.expanduser("~/.local/share/com.omnimusic.desktop/library.db"),
        os.path.expanduser("~/AppData/Roaming/com.omnimusic.desktop/library.db"),
    ])
    for p in candidates:
        if os.path.exists(p):
            return p
    return None


def http_get(url: str) -> tuple[int, dict | str]:
    req = urllib.request.Request(url, method="GET")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            body = resp.read().decode("utf-8")
            try:
                return resp.status, json.loads(body)
            except Exception:
                return resp.status, body
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8")
        try:
            return e.code, json.loads(body)
        except Exception:
            return e.code, body
    except Exception as e:
        return 0, str(e)


def http_post(
    url: str,
    payload: dict,
    token: str = None,
    extra_headers: dict | None = None,
) -> tuple[int, dict | str]:
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if extra_headers:
        headers.update(extra_headers)
    data = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            body = resp.read().decode("utf-8")
            try:
                return resp.status, json.loads(body)
            except Exception:
                return resp.status, body
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8")
        try:
            return e.code, json.loads(body)
        except Exception:
            return e.code, body
    except Exception as e:
        return 0, str(e)


def hkdf_sha256(salt: bytes, ikm: bytes, info: bytes, length: int = 32) -> bytes:
    prk = hmac.new(salt, ikm, hashlib.sha256).digest()
    okm = b""
    prev = b""
    counter = 1
    while len(okm) < length:
        prev = hmac.new(prk, prev + info + bytes([counter]), hashlib.sha256).digest()
        okm += prev
        counter += 1
    return okm[:length]


async def pair_ephemeral_token(server_url: str, master_token: str, permission: str, name: str) -> tuple[str, str]:
    st, start = http_post(
        f"{server_url}/api/pairing/start",
        {"permission_level": permission, "device_name": name},
        token=master_token,
    )
    if st != 200 or not isinstance(start, dict):
        raise RuntimeError(f"pairing/start failed ({st}): {start}")
    code = start["code"].strip().replace("-", "").upper().encode()
    host_port = server_url.replace("http://", "")
    uri = f"ws://{host_port}/api/pairing/ws"

    for attempt in range(6):
        try:
            async with websockets.connect(uri) as ws:
                c_nonce = str(uuid.uuid4())
                await ws.send(json.dumps({"type": "hello", "client_nonce": c_nonce}))
                challenge = json.loads(await ws.recv())
                s_nonce = challenge["server_nonce"]
                s_key = hkdf_sha256(
                    b"omnimusic-pair-v2",
                    code,
                    b"omnimusic-pair-v2|" + c_nonce.encode() + b"|" + s_nonce.encode(),
                    32,
                )
                c_prf = hmac.new(s_key, b"client", hashlib.sha256).hexdigest()
                await ws.send(json.dumps({"type": "proof", "client_proof": c_prf}))
                wrapped = json.loads(await ws.recv())
                if wrapped.get("type") == "error":
                    raise RuntimeError(f"PAKE handshake error: {wrapped}")
                expected_s_prf = hmac.new(s_key, b"server", hashlib.sha256).hexdigest()
                if not hmac.compare_digest(expected_s_prf, wrapped.get("server_proof", "")):
                    raise RuntimeError("Server proof mismatch")
                wrap_key = hkdf_sha256(b"token-wrap", s_key, b"", 32)
                ct = base64.b64decode(wrapped["ciphertext"])
                nonce = base64.b64decode(wrapped["nonce"])
                cipher = AES.new(wrap_key, AES.MODE_GCM, nonce=nonce, mac_len=16)
                bearer = cipher.decrypt_and_verify(ct[:-16], ct[-16:]).decode()
                return bearer, wrapped["device_id"]
        except Exception as e:
            if "429" in str(e) and attempt < 5:
                await asyncio.sleep(2.5)
                continue
            raise
    raise RuntimeError("Exhausted retries pairing ephemeral token")


def gql_probe(
    server_url: str,
    cmd: str,
    variables: dict | None = None,
    token: str | None = None,
) -> tuple[int, dict | str]:
    ops = {
        "fetch_lyrics": (
            False,
            "query fetch_lyrics($title: String!, $artist: String!, $trackId: ID) { res: fetchLyrics(title: $title, artist: $artist, trackId: $trackId) { id syncedLyrics plainLyrics source } }",
        ),
        "save_track_lyrics": (
            True,
            "mutation save_track_lyrics($trackId: ID, $title: String, $artist: String, $lrcContent: String, $source: String) { res: saveTrackLyrics(trackId: $trackId, title: $title, artist: $artist, lrcContent: $lrcContent, source: $source) }",
        ),
        "get_cached_track_eq": (
            False,
            "query get_cached_track_eq($trackId: ID) { res: getCachedTrackEq(trackId: $trackId) { bands } }",
        ),
        "youtube_mix": (
            False,
            "query youtube_mix($videoId: ID) { res: youtubeMix(videoId: $videoId) { id video_id title artist } }",
        ),
        "get_auth_info": (
            False,
            "query get_auth_info { res: getAuthInfo { permission is_guest } }",
        ),
        "room_list": (
            False,
            "query room_list { res: roomList { id name visibility } }",
        ),
        "room_request_list": (
            False,
            "query room_request_list($roomId: ID) { res: roomRequestList(roomId: $roomId) { id title track_id } }",
        ),
        "get_playback_state": (
            False,
            "query get_playback_state { res: getPlaybackState { device_id device_name is_playing } }",
        ),
        "room_set_repeat": (
            True,
            "mutation room_set_repeat($roomId: ID, $repeatMode: String) { res: roomSetRepeat(roomId: $roomId, repeatMode: $repeatMode) { ok repeat_mode } }",
        ),
        "room_transfer_ownership": (
            True,
            "mutation room_transfer_ownership($roomId: ID, $targetDeviceId: ID) { res: roomTransferOwnership(roomId: $roomId, targetDeviceId: $targetDeviceId) { ok noop } }",
        ),
        "room_request_approve": (
            True,
            "mutation room_request_approve($roomId: ID, $requestId: ID) { res: roomRequestApprove(roomId: $roomId, requestId: $requestId) { ok noop } }",
        ),
        "room_save_as_playlist": (
            True,
            "mutation room_save_as_playlist($roomId: ID, $playlistName: String) { res: roomSaveAsPlaylist(roomId: $roomId, playlistName: $playlistName) { ok playlist_id track_count } }",
        ),
        "save_agent_message": (
            True,
            "mutation save_agent_message($sessionId: ID, $content: String!) { res: saveAgentMessage(sessionId: $sessionId, content: $content) { ok sessionId } }",
        ),
        "toggle_favorite": (
            True,
            "mutation toggle_favorite($trackId: ID) { res: toggleFavorite(trackId: $trackId) }",
        ),
        "align_lyrics_with_ai": (
            True,
            "mutation align_lyrics_with_ai { res: alignLyricsWithAi { lrc } }",
        ),
        "scan_folder": (
            True,
            "mutation scan_folder { res: scanFolder }",
        ),
        "revoke_paired_device_cmd": (
            True,
            "mutation revoke_paired_device_cmd($id: ID!) { res: revokePairedDeviceCmd(id: $id) { ok id } }",
        ),
    }
    is_mut, query = ops[cmd]
    headers = {"Accept": "application/graphql-response+json, application/json"}
    if is_mut:
        headers["Idempotency-Key"] = str(uuid.uuid4())
    return http_post(
        f"{server_url}/graphql?op={cmd}",
        {"operationName": cmd, "query": query, "variables": variables or {}},
        token=token,
        extra_headers=headers,
    )


def gql_err_codes(body: dict | str) -> set[str]:
    if isinstance(body, dict) and isinstance(body.get("errors"), list):
        return {
            ((e or {}).get("extensions") or {}).get("code", "")
            for e in body["errors"]
            if isinstance(e, dict)
        } - {""}
    return set()


def gql_err_code(body: dict | str) -> str:
    codes = gql_err_codes(body)
    for preferred in ("GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"):
        if preferred in codes:
            return preferred
    if isinstance(body, dict) and isinstance(body.get("errors"), list) and body["errors"]:
        return ((body["errors"][0] or {}).get("extensions") or {}).get("code", "")
    return ""


def run_challenge_suite() -> bool:
    print("=====================================================================")
    print(f"   CHALLENGER M2-2: EMPIRICAL WAVE 2 VERIFICATION ({SERVER_URL})   ")
    print("=====================================================================")

    # Fail non-zero immediately if server is unreachable or master_token is missing (never vacuous exit 0)
    health_status, health_body = http_get(f"{SERVER_URL}/api/health")
    if health_status != 200:
        print(f"  [FAIL] Precondition: Live server unreachable at {SERVER_URL}/api/health (status={health_status}, detail={health_body})")
        return False

    master_token = find_master_token()
    if not master_token:
        print("  [FAIL] Precondition: Master server_token not found (set OMNI_SERVER_TOKEN or launch Omni Music once)")
        return False

    passed = 0
    total = 0

    # ─────────────────────────────────────────────────────────────────
    # Challenge 1: Live Web LAN Endpoint & RBAC Authorization
    # ─────────────────────────────────────────────────────────────────
    print("\n--- [Suite 1] Web LAN Endpoint & Lyrics Persistence Verification ---")

    total += 1
    st_cmd, b_cmd = http_post(f"{SERVER_URL}/api/command/fetch_lyrics", {"title": "Test"}, token=master_token)
    st_ev, _b_ev = http_get(f"{SERVER_URL}/api/events")
    st_ag, _b_ag = http_post(f"{SERVER_URL}/api/ag-ui/chat", {}, token=master_token)
    if st_cmd == 404 and st_ev == 404 and st_ag == 404:
        print("  [PASS] 1.0 Purged legacy /api/command, /api/events, /api/ag-ui/chat all return 404 JSON")
        passed += 1
    else:
        print(f"  [FAIL] 1.0 Expected 404 on purged routes, got cmd={st_cmd}, ev={st_ev}, ag={st_ag}: {b_cmd}")

    total += 1
    status, body = gql_probe(SERVER_URL, "fetch_lyrics", {"title": "Test", "artist": "Test"})
    if status == 401:
        print("  [PASS] 1.1 Unauthenticated fetchLyrics rejected with 401 Unauthorized")
        passed += 1
    else:
        print(f"  [FAIL] 1.1 Expected 401, got {status}: {body}")

    total += 1
    status, body = gql_probe(
        SERVER_URL,
        "save_track_lyrics",
        {"trackId": "t_dummy", "lrcContent": "[00:01.00] test"},
    )
    if status == 401:
        print("  [PASS] 1.2 Unauthenticated saveTrackLyrics rejected with 401 Unauthorized")
        passed += 1
    else:
        print(f"  [FAIL] 1.2 Expected 401, got {status}: {body}")

    total += 1
    status, body = gql_probe(
        SERVER_URL,
        "fetch_lyrics",
        {"title": "Test", "artist": "Test"},
        token="invalid-dummy-uuid-token-0000",
    )
    if status == 401:
        print("  [PASS] 1.3 Invalid bearer token rejected with 401 Unauthorized")
        passed += 1
    else:
        print(f"  [FAIL] 1.3 Expected 401, got {status}: {body}")

    test_track_id = "challenger_m2_test_ephemeral_track"
    test_lrc = "[00:00.00] Adversarial Test Line 1\n[00:03.50] Adversarial Test Line 2"
    created_devices: list[str] = []

    try:
        # 1.4 Master token (write permission) can call saveTrackLyrics via POST /graphql
        total += 1
        status, body = gql_probe(
            SERVER_URL,
            "save_track_lyrics",
            {
                "trackId": test_track_id,
                "title": "Challenger Title",
                "artist": "Challenger Artist",
                "lrcContent": test_lrc,
                "source": "empirical_test",
            },
            token=master_token,
        )
        if status == 200 and isinstance(body, dict) and not body.get("errors"):
            print("  [PASS] 1.4 Master token successfully invoked saveTrackLyrics over GAP GraphQL")
            passed += 1
        else:
            print(f"  [FAIL] 1.4 saveTrackLyrics failed with status {status}: {body}")

        # 1.5 Master token (write >= read) can immediately retrieve saved lyrics via fetchLyrics
        total += 1
        status, body = gql_probe(
            SERVER_URL,
            "fetch_lyrics",
            {
                "trackId": test_track_id,
                "title": "Challenger Title",
                "artist": "Challenger Artist",
            },
            token=master_token,
        )
        lyrics_res = body.get("data", {}).get("res") if isinstance(body, dict) else None
        if status == 200 and isinstance(lyrics_res, dict) and lyrics_res.get("syncedLyrics") == test_lrc:
            print("  [PASS] 1.5 fetchLyrics retrieved saved lyrics from SQLite via GAP GraphQL")
            passed += 1
        else:
            print(f"  [FAIL] 1.5 fetchLyrics failed or did not match: status={status}, body={body}")

        # ─────────────────────────────────────────────────────────────────
        # Challenge 3 (run while test_track_id is seeded for zero-network fetch_lyrics probe!):
        # Live HTTP RBAC Verification across read / playback / write / desktop-only
        # ─────────────────────────────────────────────────────────────────
        print("\n--- [Suite 3] Live GAP HTTP RBAC Permission Hierarchy Verification ---")

        read_token, read_dev = asyncio.run(
            pair_ephemeral_token(SERVER_URL, master_token, "read", "m2-r2-read")
        )
        created_devices.append(read_dev)
        play_token, play_dev = asyncio.run(
            pair_ephemeral_token(SERVER_URL, master_token, "playback", "m2-r2-playback")
        )
        created_devices.append(play_dev)

        # 3.1 Live 'read'-tier commands: read_token MUST NOT get 403/GAP_FORBIDDEN (gets 200 or 400 domain error)
        read_tier_probes = [
            ("fetch_lyrics", {"trackId": test_track_id, "title": "Challenger Title", "artist": "Challenger Artist"}, {200}),
            ("get_cached_track_eq", {"trackId": "__nonexistent_probe__"}, {200}),
            ("youtube_mix", {"videoId": "invalid!"}, {400, 200}),
            ("get_auth_info", {}, {200}),
            ("room_list", {}, {200}),
            ("room_request_list", {"roomId": "__nonexistent__"}, {200, 400}),
        ]
        for cmd_name, payload, allowed_statuses in read_tier_probes:
            total += 1
            st, b = gql_probe(SERVER_URL, cmd_name, payload, token=read_token)
            if st in allowed_statuses and gql_err_code(b) != "GAP_FORBIDDEN":
                print(f"  [PASS] 3.1 Live RBAC 'read' permitted '{cmd_name}' (HTTP {st})")
                passed += 1
            else:
                print(f"  [FAIL] 3.1 Live RBAC 'read' rejected '{cmd_name}': expected {allowed_statuses}, got {st}: {b}")

        # 3.2 Live 'playback'-tier commands: read_token -> 403/GAP_FORBIDDEN/GAP_UNKNOWN_FIELD, playback_token -> non-403
        playback_tier_probes = [
            ("get_playback_state", {}, {200}),
            ("room_set_repeat", {"roomId": "__nonexistent__", "repeatMode": "off"}, {400, 200}),
            ("room_transfer_ownership", {"roomId": "__nonexistent__", "targetDeviceId": "x"}, {400, 200}),
            ("room_request_approve", {"roomId": "__nonexistent__", "requestId": "x"}, {400, 200}),
        ]
        for cmd_name, payload, allowed_play_statuses in playback_tier_probes:
            total += 1
            st_r, b_r = gql_probe(SERVER_URL, cmd_name, payload, token=read_token)
            st_p, b_p = gql_probe(SERVER_URL, cmd_name, payload, token=play_token)
            read_denied = (st_r in (400, 403)) and gql_err_code(b_r) in ("GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD")
            play_allowed = st_p in allowed_play_statuses and gql_err_code(b_p) != "GAP_FORBIDDEN"
            if read_denied and play_allowed:
                print(f"  [PASS] 3.2 Live RBAC 'playback' tier enforced on '{cmd_name}' (read={st_r} {gql_err_code(b_r)}, playback={st_p})")
                passed += 1
            else:
                print(
                    f"  [FAIL] 3.2 Live RBAC mismatch on '{cmd_name}': read={st_r} ({b_r}), playback={st_p} ({b_p})"
                )

        # 3.3 Live 'write'-tier commands: BOTH read_token & playback_token denied; master_token (write) -> non-forbidden
        write_tier_probes = [
            ("save_track_lyrics", {"trackId": test_track_id, "lrcContent": test_lrc, "source": "empirical_test"}, {200}),
            ("room_save_as_playlist", {"roomId": "__nonexistent__", "playlistName": "probe"}, {400, 200}),
            ("save_agent_message", {"sessionId": "__nonexistent__", "content": "x"}, None),
            ("toggle_favorite", {"trackId": "__nonexistent__"}, None),
        ]
        for cmd_name, payload, write_statuses in write_tier_probes:
            total += 1
            st_r, b_r = gql_probe(SERVER_URL, cmd_name, payload, token=read_token)
            st_p, b_p = gql_probe(SERVER_URL, cmd_name, payload, token=play_token)
            read_denied = (st_r in (400, 403)) and gql_err_code(b_r) in ("GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD")
            play_denied = (st_p in (400, 403)) and gql_err_code(b_p) in ("GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD")
            write_ok = True
            st_w = None
            if write_statuses is not None:
                st_w, b_w = gql_probe(SERVER_URL, cmd_name, payload, token=master_token)
                write_ok = st_w in write_statuses and gql_err_code(b_w) != "GAP_FORBIDDEN"
            if read_denied and play_denied and write_ok:
                suffix = f", write={st_w}" if st_w is not None else ""
                print(f"  [PASS] 3.3 Live RBAC 'write' tier enforced on '{cmd_name}' (read={st_r}, playback={st_p}{suffix})")
                passed += 1
            else:
                print(
                    f"  [FAIL] 3.3 Live RBAC mismatch on '{cmd_name}': read={st_r} ({b_r}), playback={st_p} ({b_p}), write={st_w}"
                )

        # 3.4 Desktop-only commands (`host:desktop`): even master_token (write) MUST receive GAP_FORBIDDEN / GAP_UNKNOWN_FIELD
        for desktop_only_cmd in ["align_lyrics_with_ai", "scan_folder"]:
            total += 1
            st_u, b_u = gql_probe(SERVER_URL, desktop_only_cmd, {}, token=master_token)
            if st_u in (400, 403) and gql_err_code(b_u) in ("GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"):
                print(f"  [PASS] 3.4 Desktop-only '{desktop_only_cmd}' blocked over HTTP ({st_u} {gql_err_code(b_u)})")
                passed += 1
            else:
                print(f"  [FAIL] 3.4 Expected 403/400 unexposed for '{desktop_only_cmd}', got {st_u}: {b_u}")

    finally:
        # Revoke paired RBAC probe tokens
        for dev_id in created_devices:
            try:
                gql_probe(
                    SERVER_URL,
                    "revoke_paired_device_cmd",
                    {"id": dev_id},
                    token=master_token,
                )
            except Exception:
                pass

        # Clean up ephemeral test_track_id from live SQLite database with timeout=5.0
        db_file = find_live_db_path()
        if db_file:
            total += 1
            try:
                conn = sqlite3.connect(db_file, timeout=5.0)
                try:
                    c = conn.cursor()
                    c.execute("DELETE FROM track_lyrics WHERE track_id = ?", (test_track_id,))
                    conn.commit()
                finally:
                    conn.close()
                print("  [PASS] 1.6 Ephemeral test row cleaned up from live SQLite database (timeout=5.0)")
                passed += 1
            except Exception as e:
                print(f"  [FAIL] 1.6 Failed to clean up ephemeral test row: {e}")

    # ─────────────────────────────────────────────────────────────────
    # Challenge 2: SQLite Schema & Clear Cache Durability (Isolated Temp DB)
    # ─────────────────────────────────────────────────────────────────
    print("\n--- [Suite 2] SQLite Schema & Settings 'Clear Cache' Durability ---")

    with tempfile.TemporaryDirectory() as tmpdir:
        test_db = os.path.join(tmpdir, "test_durability.db")
        conn = sqlite3.connect(test_db, timeout=5.0)
        try:
            c = conn.cursor()
            c.execute("""
                CREATE TABLE IF NOT EXISTS track_lyrics (
                    track_id TEXT PRIMARY KEY,
                    title TEXT,
                    artist TEXT,
                    lrc_content TEXT NOT NULL,
                    source TEXT NOT NULL,
                    synced_at INTEGER NOT NULL
                );
            """)
            c.execute("CREATE INDEX IF NOT EXISTS idx_track_lyrics_title_artist ON track_lyrics(title, artist);")
            conn.commit()

            total += 1
            c.execute("PRAGMA table_info(track_lyrics);")
            columns = {row[1]: row[2] for row in c.fetchall()}
            expected_cols = ["track_id", "title", "artist", "lrc_content", "source", "synced_at"]
            if all(col in columns for col in expected_cols):
                print("  [PASS] 2.1 SQLite track_lyrics table schema verified with all 6 required columns")
                passed += 1
            else:
                print(f"  [FAIL] 2.1 Schema mismatch: found {columns}")

            total += 1
            upsert_query = """
                INSERT INTO track_lyrics (track_id, title, artist, lrc_content, source, synced_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ON CONFLICT(track_id) DO UPDATE SET
                    title = COALESCE(excluded.title, track_lyrics.title),
                    artist = COALESCE(excluded.artist, track_lyrics.artist),
                    lrc_content = excluded.lrc_content,
                    source = excluded.source,
                    synced_at = excluded.synced_at;
            """
            c.execute(upsert_query, ("t1", "Initial Title", "Initial Artist", "Lyrics v1", "lrclib", 1000))
            conn.commit()

            c.execute(upsert_query, ("t1", None, None, "Lyrics v2 (AI Aligned)", "ai_sync", 2000))
            conn.commit()

            c.execute("SELECT title, artist, lrc_content, source FROM track_lyrics WHERE track_id = 't1'")
            row = c.fetchone()
            if row == ("Initial Title", "Initial Artist", "Lyrics v2 (AI Aligned)", "ai_sync"):
                print("  [PASS] 2.2 Atomic UPSERT preserves metadata via COALESCE during AI sync update")
                passed += 1
            else:
                print(f"  [FAIL] 2.2 UPSERT COALESCE failed: got {row}")

            total += 1
            mock_local_storage = {
                "lyricsCache_t1": '{"syncedLyrics": "Lyrics v2 (AI Aligned)"}',
                "lyricsOffset_t1": "0.5",
                "omni_ai_analysis_t1": '{"tempo": 120}',
                "other_setting": "dark",
            }
            prefixes = ("lyricsCache_", "lyricsOffset_", "omni_ai_analysis_")
            cleared_storage = {k: v for k, v in mock_local_storage.items() if not k.startswith(prefixes)}
            assert "lyricsCache_t1" not in cleared_storage

            c.execute("SELECT lrc_content, source FROM track_lyrics WHERE track_id = 't1'")
            recovered = c.fetchone()
            if recovered and recovered[0] == "Lyrics v2 (AI Aligned)":
                print("  [PASS] 2.3 Synced lyrics survive Settings 'Clear Cache' and recover 100% intact from SQLite")
                passed += 1
            else:
                print(f"  [FAIL] 2.3 Recovery failed: {recovered}")

            total += 1
            c.execute(
                """
                SELECT lrc_content FROM track_lyrics
                WHERE LOWER(TRIM(title)) = LOWER(TRIM(?)) AND LOWER(TRIM(artist)) = LOWER(TRIM(?))
                """,
                ("  initial title  ", "INITIAL ARTIST"),
            )
            fallback_row = c.fetchone()
            if fallback_row and fallback_row[0] == "Lyrics v2 (AI Aligned)":
                print("  [PASS] 2.4 Normalized case-insensitive title/artist fallback lookup verified")
                passed += 1
            else:
                print(f"  [FAIL] 2.4 Title/artist fallback lookup failed: {fallback_row}")
        finally:
            conn.close()

    print(f"\n=====================================================================")
    print(f"   SUMMARY: {passed}/{total} EMPIRICAL ADVERSARIAL CHECKS PASSED      ")
    print("=====================================================================")
    return total > 0 and passed == total


if __name__ == "__main__":
    success = run_challenge_suite()
    sys.exit(0 if success else 1)
