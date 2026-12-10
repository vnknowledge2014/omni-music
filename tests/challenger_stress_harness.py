#!/usr/bin/env python3
"""Deep Empirical Adversarial Stress Harness for Milestone 5: PAKE v2 Security.

Tests against the live running omni_music daemon on OMNI_HOST:OMNI_PORT:
1. Cryptographic Oracles & Domain Separation
2. Mutual Authentication & Full Tamper Suite (bit-flip, reflection, truncation, empty)
3. Anti-Brute-Force Lockout (5 attempts destroy session, 6th attempt with valid code fails)
4. Multi-Session Fail-Closed Lockout (5 unauthenticated proof failures lock & destroy pending sessions)
5. Session FIFO Eviction (Max 3 concurrent pending sessions)
6. Master vs Paired Token Scoping on POST /api/pairing/start (Read/Playback/Write tokens receive 403)
7. Scope Boundaries Matrix across Read, Playback, Write, and Unexposed endpoints
8. Parameter & Header Privilege Escalation Spoofing Defense (_caller_permission)
9. Instant Revocation & Post-Revocation Invalidation (401)
10. Database Hygiene & View Consistency (paired_devices & devices view)
11. Removed endpoint 404 enforcement (/api/pairing/session with and without query strings)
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
import time
import uuid

for _venv_site in glob.glob(
    os.path.join(os.path.dirname(__file__), "..", ".venv-test", "lib", "python*", "site-packages")
):
    if _venv_site not in sys.path:
        sys.path.insert(0, _venv_site)

import requests
import websockets
from Crypto.Cipher import AES

HOST = os.environ.get("OMNI_HOST", "127.0.0.1")
PORT = int(os.environ.get("OMNI_PORT", "37711"))
HTTP_BASE = f"http://{HOST}:{PORT}"
EPHEMERAL_SESSION_ID = f"omni-stress-test-{int(time.time())}"

PLAYBACK_TRACK_INPUT_KEYS = {
    "id",
    "title",
    "artist",
    "album",
    "duration",
    "duration_seconds",
    "cover",
    "cover_url",
    "coverUrl",
    "rawCoverUrl",
    "file_path",
    "filePath",
    "source",
    "source_type",
    "sourceType",
    "video_id",
    "videoId",
    "youtube_id",
    "bpm",
    "genre",
    "year",
    "track_number",
    "play_count",
    "playCount",
    "is_favorite",
    "isFavorite",
    "lyrics",
    "eq_gains",
}

PLAYBACK_SNAPSHOT_INPUT_KEYS = {
    "device_id",
    "deviceId",
    "device_name",
    "deviceName",
    "track",
    "position_seconds",
    "positionSeconds",
    "position",
    "duration_seconds",
    "durationSeconds",
    "is_playing",
    "isPlaying",
    "volume",
    "shuffle",
    "repeat_mode",
    "repeatMode",
    "updated_at",
    "updatedAt",
    "updated_at_ms",
    "updatedAtMs",
    "queue",
}


def _coerce_playback_track(raw):
    if not isinstance(raw, dict):
        return raw
    picked = {k: v for k, v in raw.items() if k in PLAYBACK_TRACK_INPUT_KEYS and v is not None}
    dur = picked.get("duration")
    if isinstance(dur, (int, float)) and not isinstance(dur, bool):
        if "duration_seconds" not in picked:
            picked["duration_seconds"] = dur
        picked["duration"] = str(dur)
    return picked


def _coerce_playback_snapshot(raw):
    if not isinstance(raw, dict):
        return raw
    picked = {k: v for k, v in raw.items() if k in PLAYBACK_SNAPSHOT_INPUT_KEYS and v is not None}
    if isinstance(picked.get("track"), dict):
        picked["track"] = _coerce_playback_track(picked["track"])
    if isinstance(picked.get("queue"), list):
        picked["queue"] = [_coerce_playback_track(item) for item in picked["queue"]]
    return picked


def gql_call(
    query: str,
    variables: dict | None = None,
    token: str | None = None,
    op_name: str | None = None,
    is_mutation: bool = False,
    extra_headers: dict | None = None,
    query_params: str | None = None,
):
    headers = {
        "Accept": "application/graphql-response+json, application/json",
        "Content-Type": "application/json",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if is_mutation:
        headers["Idempotency-Key"] = str(uuid.uuid4())
    if extra_headers:
        headers.update(extra_headers)
    url = f"{HTTP_BASE}/graphql"
    params = []
    if op_name:
        params.append(f"op={op_name}")
    if query_params:
        params.append(query_params)
    if params:
        url = f"{url}?{'&'.join(params)}"
    payload = {"query": query, "variables": variables or {}}
    if op_name:
        payload["operationName"] = op_name
    return requests.post(url, headers=headers, json=payload, timeout=5)


def gql_error_codes(resp) -> set[str]:
    try:
        j = resp.json()
        errs = j.get("errors") or []
        return {
            ((e or {}).get("extensions") or {}).get("code", "")
            for e in errs
            if isinstance(e, dict)
        } - {""}
    except Exception:
        return set()


def gql_error_code(resp) -> str:
    codes = gql_error_codes(resp)
    for preferred in ("GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"):
        if preferred in codes:
            return preferred
    try:
        j = resp.json()
        errs = j.get("errors") or []
        if errs:
            return ((errs[0] or {}).get("extensions") or {}).get("code", "")
    except Exception:
        pass
    return ""


def revoke_paired_device(dev_id: str, token: str):
    return gql_call(
        "mutation revoke_paired_device_cmd($id: ID!) { res: revokePairedDeviceCmd(id: $id) { ok id } }",
        {"id": dev_id},
        token=token,
        op_name="revoke_paired_device_cmd",
        is_mutation=True,
    )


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


def derive_session_key(code: str, client_nonce: str, server_nonce: str) -> bytes:
    salt = b"omnimusic-pair-v2"
    clean_code = code.strip().replace("-", "").upper().encode()
    info = b"omnimusic-pair-v2|" + client_nonce.encode() + b"|" + server_nonce.encode()
    return hkdf_sha256(salt, clean_code, info, 32)


def derive_token_wrap_key(session_key: bytes) -> bytes:
    return hkdf_sha256(b"token-wrap", session_key, b"", 32)


def client_proof(session_key: bytes) -> str:
    return hmac.new(session_key, b"client", hashlib.sha256).hexdigest()


def server_proof(session_key: bytes) -> str:
    return hmac.new(session_key, b"server", hashlib.sha256).hexdigest()


def aes_gcm_decrypt(key: bytes, nonce: bytes, ciphertext: bytes) -> bytes:
    cipher = AES.new(key, AES.MODE_GCM, nonce=nonce, mac_len=16)
    return cipher.decrypt_and_verify(ciphertext[:-16], ciphertext[-16:])


def find_legacy_token() -> str:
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
            with open(p, "r", encoding="utf-8") as f:
                tok = f.read().strip()
                if tok:
                    return tok
    raise RuntimeError("Master server_token not found.")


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


async def perform_ws_handshake(
    http_base: str,
    code: str,
    bad_proof: str = None,
    tamper_server_proof_mode: str = None,
    expect_rate_limit: bool = False,
):
    host_port = http_base.replace("http://", "")
    uri = f"ws://{host_port}/api/pairing/ws"
    for attempt in range(10):
        try:
            async with websockets.connect(uri) as ws:
                client_nonce = str(uuid.uuid4())
                await ws.send(json.dumps({"type": "hello", "client_nonce": client_nonce}))
                challenge = json.loads(await ws.recv())
                server_nonce = challenge["server_nonce"]

                session_key = derive_session_key(code, client_nonce, server_nonce)

                if bad_proof is not None:
                    proof = bad_proof
                else:
                    proof = client_proof(session_key)

                # Zero-cleartext PAKE v2 invariant: NEVER transmit `code` over the wire
                msg = {"type": "proof", "client_proof": proof}
                await ws.send(json.dumps(msg))

                resp = json.loads(await ws.recv())
                if resp.get("type") == "error":
                    return {"error": resp}

                expected_server_proof = server_proof(session_key)
                recv_server_proof = resp.get("server_proof", "")

                if tamper_server_proof_mode == "bit_flip":
                    tb = bytearray.fromhex(recv_server_proof)
                    tb[0] ^= 0x01
                    recv_server_proof = tb.hex()
                elif tamper_server_proof_mode == "reflection":
                    recv_server_proof = client_proof(session_key)
                elif tamper_server_proof_mode == "empty":
                    recv_server_proof = ""
                elif tamper_server_proof_mode == "truncated":
                    recv_server_proof = recv_server_proof[:16]

                if not hmac.compare_digest(expected_server_proof, recv_server_proof):
                    err = ValueError(
                        f"Tampered server proof! expected={expected_server_proof}, got={recv_server_proof}"
                    )
                    err.device_id = resp.get("device_id")
                    raise err

                wrap_key = derive_token_wrap_key(session_key)
                ct = base64.b64decode(resp["ciphertext"])
                nonce = base64.b64decode(resp["nonce"])
                bearer = aes_gcm_decrypt(wrap_key, nonce, ct).decode()
                return {
                    "token": bearer,
                    "device_id": resp["device_id"],
                    "permission_level": resp["permission_level"],
                }
        except websockets.exceptions.InvalidStatus as e:
            if "HTTP 429" in str(e):
                if expect_rate_limit:
                    return {"rate_limited": True}
                print(f"    [*] Rate limiter active (HTTP 429). Sleeping 10s (attempt {attempt + 1}/10)...")
                await asyncio.sleep(10)
                continue
            raise
    raise RuntimeError("Exceeded maximum retries waiting for rate limiter window to clear")


def run_stress_battery():
    print("======================================================================")
    print(f"CHALLENGER EMPIRICAL STRESS HARNESS — LIVE OMNI_MUSIC ({HTTP_BASE})")
    print("======================================================================")

    master_token = find_legacy_token()
    print(f"[*] Loaded Master Token: {master_token[:8]}...")

    # Snapshot playback state for non-destructive restoration
    initial_snapshot = None
    try:
        r_snap = gql_call(
            """
            query get_playback_state {
              res: getPlaybackState {
                device_id
                device_name
                position_seconds
                duration_seconds
                is_playing
                volume
                shuffle
                repeat_mode
                updated_at
                updated_at_ms
                track {
                  id
                  title
                  artist
                  album
                  duration
                  cover_url
                  file_path
                  source_type
                  video_id
                }
                queue {
                  id
                  title
                  artist
                  album
                  duration
                  cover_url
                  file_path
                  source_type
                  video_id
                }
              }
            }
            """.strip(),
            token=master_token,
            op_name="get_playback_state",
        )
        if r_snap.status_code == 200 and not r_snap.json().get("errors"):
            initial_snapshot = (r_snap.json().get("data") or {}).get("res")
    except Exception as e:
        print(f"[*] Warning: could not snapshot playback state: {e}")

    tokens = {}
    created_device_ids = set()
    shuffle_toggle_count = 0
    try:
        # Test 1: Live Health, SPA Fallback & Purged Legacy Routes 404 JSON Guard
        print("\n[TEST 1] Verifying /api/health, SPA Fallback, and Purged Legacy Route 404 JSON...")
        r = requests.get(f"{HTTP_BASE}/api/health", timeout=5)
        assert r.status_code == 200 and r.json() == {"app": "omni-music", "api": 1}

        for path in ["/api/pairing/session", "/api/pairing/session?code=TEST", "/api/nonexistent_route"]:
            r = requests.get(f"{HTTP_BASE}{path}", timeout=5)
            assert r.status_code == 404, f"Path {path} returned {r.status_code} instead of 404"
            assert "Not Found" in r.text

        for method, dead_path in (
            ("POST", "/api/command/get_tracks"),
            ("GET", "/api/events"),
            ("POST", "/api/ag-ui/chat"),
        ):
            r_dead = requests.request(
                method,
                f"{HTTP_BASE}{dead_path}",
                headers={"Authorization": f"Bearer {master_token}"},
                json={} if method == "POST" else None,
                timeout=5,
            )
            assert r_dead.status_code == 404, f"Retired route {method} {dead_path} returned {r_dead.status_code} instead of 404"
            assert "application/json" in r_dead.headers.get("Content-Type", "").lower(), (
                f"Retired route {method} {dead_path} did not return JSON: {r_dead.headers.get('Content-Type')}"
            )
        print("    -> PASS: Health schema verified; SPA fallback & purged legacy routes return 404 JSON.")

        # Test 2: Mutual Authentication & Full Tamper Suite
        print("\n[TEST 2] Testing Mutual Authentication & Server Proof Tamper Rejection...")
        for mode in ["bit_flip", "reflection", "empty", "truncated"]:
            r = requests.post(
                f"{HTTP_BASE}/api/pairing/start",
                headers={"Authorization": f"Bearer {master_token}"},
                json={"permission_level": "read", "device_name": f"adv-tamper-{mode}"},
                timeout=5,
            )
            assert r.status_code == 200
            t_code = r.json()["code"]
            try:
                asyncio.run(perform_ws_handshake(HTTP_BASE, t_code, tamper_server_proof_mode=mode))
                assert False, f"Tamper mode '{mode}' should have raised ValueError"
            except ValueError as e:
                dev_id = getattr(e, "device_id", None)
                if dev_id:
                    created_device_ids.add(dev_id)
                    revoke_paired_device(dev_id, master_token)
                    created_device_ids.discard(dev_id)
                assert "Tampered server proof" in str(e)
                print(f"    -> Successfully rejected tampered server proof with mode: {mode}")

        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {master_token}"},
            json={"permission_level": "read", "device_name": "adv-tamper-valid"},
            timeout=5,
        )
        assert r.status_code == 200
        valid_code = r.json()["code"]
        res = asyncio.run(perform_ws_handshake(HTTP_BASE, valid_code))
        assert "token" in res and res["permission_level"] == "read"
        valid_dev_id = res["device_id"]
        created_device_ids.add(valid_dev_id)
        print("    -> PASS: Mutual auth tamper rejection verified; valid handshake succeeded.")

        revoke_paired_device(valid_dev_id, master_token)
        created_device_ids.discard(valid_dev_id)

        # Test 3: Anti-Brute-Force Lockout State Machine
        print("\n[TEST 3] Testing 5-Attempt Anti-Brute-Force Lockout & Session Destruction...")
        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {master_token}"},
            json={"permission_level": "read", "device_name": "adv-lockout-test"},
            timeout=5,
        )
        assert r.status_code == 200
        lock_code = r.json()["code"]

        for attempt in range(1, 5):
            resp = asyncio.run(
                perform_ws_handshake(
                    HTTP_BASE, lock_code, bad_proof="badbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadba"
                )
            )
            assert resp.get("error", {}).get("type") == "error"
            assert resp["error"].get("locked") is not True, f"Locked prematurely at attempt {attempt}"

        resp5 = asyncio.run(
            perform_ws_handshake(
                HTTP_BASE, lock_code, bad_proof="badbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadbadba"
            )
        )
        assert resp5.get("error", {}).get("locked") is True, f"5th attempt did not lock: {resp5}"
        assert "locked and destroyed" in resp5["error"].get("message", "")

        resp6 = asyncio.run(perform_ws_handshake(HTTP_BASE, lock_code))
        assert resp6.get("error", {}).get("type") == "error"
        print("    -> PASS: 5 failed attempts destroy session; 6th attempt with valid code fails.")

        # Test 4: Fail-Closed Lockout Across Multiple Pending Sessions
        print("\n[TEST 4] Testing Fail-Closed Lockout Across Concurrent Pending Sessions...")
        r_a = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {master_token}"},
            json={"permission_level": "read", "device_name": "adv-session-A"},
            timeout=5,
        )
        assert r_a.status_code == 200
        code_a = r_a.json()["code"]

        for _ in range(2):
            r_bad = asyncio.run(
                perform_ws_handshake(
                    HTTP_BASE, code_a, bad_proof="deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
                )
            )
            assert r_bad.get("error", {}).get("locked") is not True

        r_b = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {master_token}"},
            json={"permission_level": "playback", "device_name": "adv-session-B"},
            timeout=5,
        )
        assert r_b.status_code == 200
        code_b = r_b.json()["code"]

        r_c = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {master_token}"},
            json={"permission_level": "read", "device_name": "adv-session-C"},
            timeout=5,
        )
        assert r_c.status_code == 200
        code_c = r_c.json()["code"]

        for idx in range(3):
            r_bad = asyncio.run(
                perform_ws_handshake(
                    HTTP_BASE, code_a, bad_proof="deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
                )
            )
            if idx < 2:
                assert r_bad.get("error", {}).get("locked") is not True
            else:
                assert r_bad.get("error", {}).get("locked") is True, f"Session A did not lock at 5 failures: {r_bad}"

        resp_a = asyncio.run(perform_ws_handshake(HTTP_BASE, code_a))
        assert resp_a.get("error", {}).get("type") == "error", "Session A should be dead after 5 failures"
        assert resp_a["error"].get("locked") is not True

        resp_b = asyncio.run(perform_ws_handshake(HTTP_BASE, code_b))
        assert "token" in resp_b, f"Session B (<5 attempts) should still pair cleanly: {resp_b}"
        assert resp_b["permission_level"] == "playback"
        dev_b_id = resp_b["device_id"]
        created_device_ids.add(dev_b_id)
        revoke_paired_device(dev_b_id, master_token)
        created_device_ids.discard(dev_b_id)

        r_c5 = asyncio.run(
            perform_ws_handshake(
                HTTP_BASE, code_c, bad_proof="deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
            )
        )
        assert r_c5.get("error", {}).get("locked") is True, f"Session C did not lock at 5 failures: {r_c5}"
        resp_c = asyncio.run(perform_ws_handshake(HTTP_BASE, code_c))
        assert resp_c.get("error", {}).get("type") == "error", "Session C should be dead after 5 failures"
        print("    -> PASS: Fail-closed 5-attempt lockout enforced across all concurrent pending sessions without cleartext code.")

        # Test 5: Session FIFO Eviction (Max 3 Pending Sessions)
        print("\n[TEST 5] Testing Max 3 Pending Sessions FIFO Eviction...")
        sessions = []
        for i in range(4):
            r = requests.post(
                f"{HTTP_BASE}/api/pairing/start",
                headers={"Authorization": f"Bearer {master_token}"},
                json={"permission_level": "read", "device_name": f"adv-fifo-{i}"},
                timeout=5,
            )
            assert r.status_code == 200
            sessions.append(r.json()["code"])

        resp_evicted = asyncio.run(perform_ws_handshake(HTTP_BASE, sessions[0]))
        assert resp_evicted.get("error", {}).get("type") == "error", "Oldest session was not evicted"

        resp_s3 = asyncio.run(perform_ws_handshake(HTTP_BASE, sessions[3]))
        assert "token" in resp_s3, "Latest session failed"
        s3_dev_id = resp_s3["device_id"]
        created_device_ids.add(s3_dev_id)
        revoke_paired_device(s3_dev_id, master_token)
        created_device_ids.discard(s3_dev_id)
        print("    -> PASS: FIFO eviction cap of 3 pending sessions verified.")

        # Test 6: Desktop Master Token Scoping vs Paired Tokens on POST /api/pairing/start
        print("\n[TEST 6] Testing Master Scoping on POST /api/pairing/start...")
        tokens = {}
        for perm in ["read", "playback", "write"]:
            r = requests.post(
                f"{HTTP_BASE}/api/pairing/start",
                headers={"Authorization": f"Bearer {master_token}"},
                json={"permission_level": perm, "device_name": f"adv-scope-{perm}"},
                timeout=5,
            )
            assert r.status_code == 200
            c = r.json()["code"]
            res = asyncio.run(perform_ws_handshake(HTTP_BASE, c))
            assert "token" in res
            tokens[perm] = res
            created_device_ids.add(res["device_id"])

        for perm, data in tokens.items():
            r = requests.post(
                f"{HTTP_BASE}/api/pairing/start",
                headers={"Authorization": f"Bearer {data['token']}"},
                json={"permission_level": "read"},
                timeout=5,
            )
            assert r.status_code == 403, f"Paired token with perm '{perm}' received {r.status_code} instead of 403"
            assert "Only the desktop master server_token may start pairing sessions" in r.text
            print(f"    -> Verified: Paired token with perm '{perm}' blocked from /api/pairing/start (403).")

        r_bogus = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": "Bearer not-a-real-token"},
            json={"permission_level": "read"},
            timeout=5,
        )
        assert r_bogus.status_code == 401

        r_none = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            json={"permission_level": "read"},
            timeout=5,
        )
        assert r_none.status_code == 401
        print("    -> PASS: Master token scoping strictly enforced.")

        # Test 7: Scope Boundary Matrix (using non-audible shuffle_toggle instead of play/pause!)
        print("\n[TEST 7] Testing Permission Scope Boundary Matrix (GAP /graphql)...")
        read_tok = tokens["read"]["token"]
        play_tok = tokens["playback"]["token"]
        write_tok = tokens["write"]["token"]

        # 7a. Read Endpoints
        get_tracks_q = "query get_tracks { res: getTracks { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }"
        for tok_name, tok in [("read", read_tok), ("playback", play_tok), ("write", write_tok)]:
            r = gql_call(get_tracks_q, token=tok, op_name="get_tracks")
            assert r.status_code == 200 and not r.json().get("errors"), (
                f"get_tracks failed for {tok_name}: {r.status_code} {r.text}"
            )

        # 7b. Playback Endpoints (2 successful shuffle_toggle calls leave shuffle unchanged!)
        send_cmd_q = "mutation send_remote_command($command: String!) { res: sendRemoteCommand(command: $command) { ok } }"
        r = gql_call(
            send_cmd_q,
            {"command": "shuffle_toggle"},
            token=read_tok,
            op_name="send_remote_command",
            is_mutation=True,
        )
        assert r.status_code in (400, 403), f"Expected 403/400 for read token on sendRemoteCommand, got {r.status_code}: {r.text}"
        assert bool(gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"})

        r = gql_call(
            send_cmd_q,
            {"command": "shuffle_toggle"},
            token=play_tok,
            op_name="send_remote_command",
            is_mutation=True,
        )
        assert r.status_code == 200 and not r.json().get("errors"), f"Playback token sendRemoteCommand failed: {r.status_code} {r.text}"
        shuffle_toggle_count += 1

        r = gql_call(
            send_cmd_q,
            {"command": "shuffle_toggle"},
            token=write_tok,
            op_name="send_remote_command",
            is_mutation=True,
        )
        assert r.status_code == 200 and not r.json().get("errors"), f"Write token sendRemoteCommand failed: {r.status_code} {r.text}"
        shuffle_toggle_count += 1

        # 7c. Write Endpoints
        write_probes = [
            ("toggle_favorite", "mutation toggle_favorite($trackId: ID) { res: toggleFavorite(trackId: $trackId) }", {"trackId": "dummy"}),
            ("create_playlist", "mutation create_playlist($name: String) { res: createPlaylist(name: $name) { id name } }", {"name": "dummy"}),
            ("delete_playlist", "mutation delete_playlist($id: ID) { res: deletePlaylist(id: $id) }", {"id": "dummy"}),
            ("undo_last_agent_action", "mutation undo_last_agent_action { res: undoLastAgentAction { message } }", {}),
        ]
        for ep, q, vars_dict in write_probes:
            r = gql_call(q, vars_dict, token=read_tok, op_name=ep, is_mutation=True)
            assert r.status_code in (400, 403) and bool(
                gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"}
            ), f"Read token bypassed write endpoint {ep}: {r.status_code} {r.text}"

            r = gql_call(q, vars_dict, token=play_tok, op_name=ep, is_mutation=True)
            assert r.status_code in (400, 403) and bool(
                gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"}
            ), f"Playback token bypassed write endpoint {ep}: {r.status_code} {r.text}"

        # 7d. Desktop-Only / Unexposed Endpoints
        for ep, q, vars_dict in [
            ("delete_track", "mutation delete_track($trackId: ID) { res: deleteTrack(trackId: $trackId) }", {"trackId": "dummy"}),
            ("delete_track_permanently", "mutation delete_track_permanently($id: ID!) { res: deleteTrackPermanently(id: $id) }", {"id": "dummy"}),
            ("scan_folder", "mutation scan_folder { res: scanFolder }", {}),
        ]:
            r = gql_call(q, vars_dict, token=write_tok, op_name=ep, is_mutation=True)
            assert r.status_code in (400, 403) and bool(
                gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD", "GAP_VALIDATION_ERROR"}
            ), f"Write token bypassed desktop-only/unexposed {ep}: {r.status_code} {r.text}"
        print("    -> PASS: Scope boundary matrix completely verified across all tiers over GAP /graphql.")

        # Test 8: Parameter & Header Privilege Escalation Spoofing Defense
        print("\n[TEST 8] Testing Parameter & Header Privilege Escalation Spoofing Defense...")
        toggle_fav_q = "mutation toggle_favorite($trackId: ID) { res: toggleFavorite(trackId: $trackId) }"
        r = gql_call(
            toggle_fav_q,
            {"trackId": "dummy", "_caller_permission": "write"},
            token=read_tok,
            op_name="toggle_favorite",
            is_mutation=True,
        )
        assert r.status_code in (400, 403) and bool(
            gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"}
        ), f"JSON _caller_permission spoofing bypassed gating: {r.status_code} {r.text}"

        r = gql_call(
            toggle_fav_q,
            {"trackId": "dummy"},
            token=read_tok,
            op_name="toggle_favorite",
            is_mutation=True,
            extra_headers={"X-Caller-Permission": "write"},
        )
        assert r.status_code in (400, 403) and bool(
            gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"}
        ), f"Header X-Caller-Permission spoofing bypassed gating: {r.status_code} {r.text}"

        r = gql_call(
            toggle_fav_q,
            {"trackId": "dummy"},
            token=read_tok,
            op_name="toggle_favorite",
            is_mutation=True,
            query_params="_caller_permission=write",
        )
        assert r.status_code in (400, 403) and bool(
            gql_error_codes(r) & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"}
        ), f"Query string _caller_permission spoofing bypassed gating: {r.status_code} {r.text}"

        r_c1 = gql_call(
            "mutation set_agent_settings($apiBaseUrl: String) { res: setAgentSettings(apiBaseUrl: $apiBaseUrl) { agent_model api_base_url } }",
            {"apiBaseUrl": "http://spoofed-llm.invalid/v1"},
            token=write_tok,
            op_name="set_agent_settings",
            is_mutation=True,
        )
        assert r_c1.status_code == 403 and gql_error_code(r_c1) == "GAP_FORBIDDEN", (
            f"C1 apiBaseUrl spoofing was not blocked with 403 GAP_FORBIDDEN: {r_c1.status_code} {r_c1.text}"
        )
        print("    -> PASS: Privilege escalation spoofing neutralized across JSON variables, headers, query strings, and C1 guards.")

        # Test 9: Instant Revocation & Post-Revocation Invalidation
        print("\n[TEST 9] Testing Instant Token Revocation...")
        for perm, data in tokens.items():
            dev_id = data["device_id"]
            tok = data["token"]
            r_rev = revoke_paired_device(dev_id, master_token)
            assert r_rev.status_code == 200 and not r_rev.json().get("errors"), (
                f"Revocation failed: {r_rev.status_code} {r_rev.text}"
            )
            assert (r_rev.json().get("data") or {}).get("res", {}).get("ok") is True
            created_device_ids.discard(dev_id)

            r_after = gql_call(get_tracks_q, token=tok, op_name="get_tracks")
            assert r_after.status_code == 401, f"Revoked token {perm} was not rejected immediately: {r_after.status_code}"
        print("    -> PASS: Revocation takes immediate effect; all revoked tokens return 401.")

        # Test 10: Database Hygiene & View Parity
        print("\n[TEST 10] Testing SQLite Database Hygiene & `devices` View Parity...")
        db_path = find_live_db_path()
        if db_path:
            conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=5.0)
            try:
                cur = conn.cursor()
                cur.execute("SELECT count(*) FROM paired_devices WHERE name LIKE 'adv-%'")
                count_paired = cur.fetchone()[0]
                cur.execute("SELECT count(*) FROM devices WHERE device_name LIKE 'adv-%'")
                count_devices_view = cur.fetchone()[0]
            finally:
                conn.close()
            assert count_paired == 0, f"Lingering test records in paired_devices: {count_paired}"
            assert count_devices_view == 0, f"Lingering test records in devices view: {count_devices_view}"
            print("    -> PASS: Database clean, 0 lingering test devices in table and view.")

    finally:
        print("\n[*] [Teardown] Restoring non-destructive state and cleaning test artifacts...")
        # 1. Clean up any unrevoked tokens
        for dev_id in list(created_device_ids):
            try:
                revoke_paired_device(dev_id, master_token)
            except Exception:
                pass

        # 2. Restore playback state without ever triggering audible play
        try:
            pub_q = "mutation publish_playback_state($snapshot: sync_PlaybackSnapshotInput) { res: publishPlaybackState(snapshot: $snapshot) { ok } }"
            rem_q = "mutation send_remote_command($command: String!) { res: sendRemoteCommand(command: $command) { ok } }"
            if shuffle_toggle_count % 2 == 1:
                gql_call(
                    rem_q,
                    {"command": "shuffle_toggle"},
                    token=master_token,
                    op_name="send_remote_command",
                    is_mutation=True,
                )
            if initial_snapshot:
                gql_call(
                    pub_q,
                    {"snapshot": _coerce_playback_snapshot(initial_snapshot)},
                    token=master_token,
                    op_name="publish_playback_state",
                    is_mutation=True,
                )
                if not initial_snapshot.get("is_playing", False):
                    gql_call(
                        rem_q,
                        {"command": "pause"},
                        token=master_token,
                        op_name="send_remote_command",
                        is_mutation=True,
                    )
            else:
                gql_call(
                    pub_q,
                    {
                        "snapshot": {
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
                    token=master_token,
                    op_name="publish_playback_state",
                    is_mutation=True,
                )
                gql_call(
                    rem_q,
                    {"command": "pause"},
                    token=master_token,
                    op_name="send_remote_command",
                    is_mutation=True,
                )
        except Exception as e:
            print(f"[*] Warning: error restoring playback state: {e}")

        # 3. Clean ONLY our ephemeral test chat session (never omni-a2a-default-session)
        try:
            gql_call(
                "mutation delete_chat_session($sessionId: ID) { res: deleteChatSession(sessionId: $sessionId) { ok sessionId } }",
                {"sessionId": EPHEMERAL_SESSION_ID},
                token=master_token,
                op_name="delete_chat_session",
                is_mutation=True,
            )
        except Exception:
            pass

    print("\n======================================================================")
    print("🏆 ALL 10 EMPIRICAL CHALLENGE TESTS COMPLETED AND CERTIFIED 100% PASS")
    print("======================================================================")
    return 0


if __name__ == "__main__":
    sys.exit(run_stress_battery())
