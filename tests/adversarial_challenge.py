#!/usr/bin/env python3
"""Adversarial stress-test suite for Omni Music live deployment & security enforcement.

Tests:
1. Health endpoint schema and unauthenticated access.
2. Token authorization boundary & invalid/unauthorized token rejection (401).
3. PAKE cryptographic challenge: bad proof rejection and valid key derivation.
4. Three-tier permission gating (read < playback < write) over live HTTP.
5. Parameter spoofing defense (_caller_permission injection prevention).
6. Post-revocation token invalidation (401).
7. Database hygiene & view consistency checks.
"""

import asyncio
import base64
import glob
import hashlib
import hmac
import json
import os
import sqlite3
import subprocess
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
EPHEMERAL_SESSION_ID = f"omni-adv-test-{int(time.time())}"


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
    ikm = code.strip().replace("-", "").upper().encode()
    info = b"omnimusic-pair-v2|" + client_nonce.encode() + b"|" + server_nonce.encode()
    return hkdf_sha256(salt, ikm, info, 32)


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


async def do_ws_handshake(
    http_base: str,
    code: str,
    bad_proof: bool = False,
    tamper_server_proof: bool = False,
    max_retries: int = 5,
):
    host_port = http_base.replace("http://", "")
    uri = f"ws://{host_port}/api/pairing/ws"
    for attempt in range(max_retries):
        try:
            async with websockets.connect(uri) as ws:
                client_nonce = str(uuid.uuid4())
                await ws.send(json.dumps({"type": "hello", "client_nonce": client_nonce}))
                challenge = json.loads(await ws.recv())
                server_nonce = challenge["server_nonce"]

                if bad_proof:
                    proof = "0000000000000000000000000000000000000000000000000000000000000000"
                    await ws.send(json.dumps({"type": "proof", "client_proof": proof}))
                    resp = json.loads(await ws.recv())
                    return resp

                session_key = derive_session_key(code, client_nonce, server_nonce)
                proof = client_proof(session_key)
                await ws.send(json.dumps({"type": "proof", "client_proof": proof}))

                wrapped = json.loads(await ws.recv())
                if wrapped.get("type") == "error":
                    if bad_proof:
                        return wrapped
                    raise RuntimeError(f"PAKE handshake error from server: {wrapped.get('message')}")

                expected_server_proof = server_proof(session_key)
                received_server_proof = wrapped.get("server_proof", "")
                if tamper_server_proof:
                    received_server_proof = "bad" + received_server_proof[3:]

                if not hmac.compare_digest(expected_server_proof, received_server_proof):
                    err = ValueError(
                        f"Server proof verification failed! Expected {expected_server_proof}, got {received_server_proof}"
                    )
                    err.device_id = wrapped.get("device_id")
                    raise err

                wrap_key = derive_token_wrap_key(session_key)
                ct = base64.b64decode(wrapped["ciphertext"])
                nonce = base64.b64decode(wrapped["nonce"])
                bearer = aes_gcm_decrypt(wrap_key, nonce, ct).decode()
                return bearer, wrapped["device_id"], wrapped["permission_level"]
        except Exception as e:
            status = getattr(e, "status_code", None)
            if status is None and hasattr(e, "response"):
                status = getattr(e.response, "status_code", None)
            is_429 = status == 429 or "429" in str(e)
            if is_429 and attempt < max_retries - 1:
                wait_sec = 2.0
                try:
                    if hasattr(e, "response") and hasattr(e.response, "headers"):
                        wait_sec = float(e.response.headers.get("Retry-After", 2.0))
                except Exception:
                    pass
                print(
                    f"[*] Rate-limited on WebSocket connect (HTTP 429), pausing {wait_sec:.1f}s (retry {attempt + 1}/{max_retries})..."
                )
                await asyncio.sleep(wait_sec)
                continue
            raise


def main():
    print(f"=== STARTING ADVERSARIAL CHALLENGE BATTERY ({HTTP_BASE}) ===")
    legacy_token = find_legacy_token()
    print(f"[*] Master token retrieved: {legacy_token[:8]}...")

    spawned_proc = None
    try:
        requests.get(f"{HTTP_BASE}/api/health", timeout=1)
    except Exception:
        bin_path = os.path.join(
            os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
            "src-tauri",
            "target",
            "debug",
            "omni_music",
        )
        if os.path.exists(bin_path):
            print(f"[*] Server not running at {HTTP_BASE}. Auto-launching {bin_path}...")
            env = os.environ.copy()
            env["OMNI_DISABLE_KEYCHAIN"] = "1"
            spawned_proc = subprocess.Popen(
                [bin_path],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            for _ in range(15):
                time.sleep(1)
                try:
                    r = requests.get(f"{HTTP_BASE}/api/health", timeout=1)
                    if r.status_code == 200:
                        print("[*] Launched server successfully.")
                        break
                except Exception:
                    pass

    try:
        run_battery(legacy_token)
        print("\n=======================================================")
        print("🎯 ALL 11 ADVERSARIAL STRESS-TEST SCENARIOS PASSED 100%")
        print("=======================================================")
        return 0
    finally:
        if spawned_proc is not None:
            print("[*] Terminating spawned server...")
            spawned_proc.terminate()
            try:
                spawned_proc.wait(timeout=5)
            except Exception:
                spawned_proc.kill()


def run_battery(legacy_token):
    # Snapshot playback state for non-destructive teardown
    initial_snapshot = None
    try:
        r_snap = requests.post(
            f"{HTTP_BASE}/api/command/get_playback_state",
            headers={"Authorization": f"Bearer {legacy_token}"},
            json={},
            timeout=5,
        )
        if r_snap.status_code == 200:
            initial_snapshot = r_snap.json()
    except Exception as e:
        print(f"[*] Warning: could not snapshot playback state: {e}")

    # 1. Health check
    r = requests.get(f"{HTTP_BASE}/api/health", timeout=5)
    assert r.status_code == 200, f"Expected 200 from health, got {r.status_code}"
    health_data = r.json()
    assert health_data == {"app": "omni-music", "api": 1}, f"Unexpected health payload: {health_data}"
    print("[PASS] 1. Live health check: 200 OK with exact schema")

    # 2. Unauthenticated access rejection
    r = requests.post(f"{HTTP_BASE}/api/pairing/start", json={"permission_level": "read"}, timeout=5)
    assert r.status_code == 401, f"Expected 401 for unauth pairing/start, got {r.status_code}"

    r = requests.post(f"{HTTP_BASE}/api/command/get_tracks", json={}, timeout=5)
    assert r.status_code == 401, f"Expected 401 for unauth get_tracks, got {r.status_code}"

    r = requests.post(
        f"{HTTP_BASE}/api/command/get_tracks",
        headers={"Authorization": "Bearer totally_bogus_token"},
        json={},
        timeout=5,
    )
    assert r.status_code == 401, f"Expected 401 for bogus bearer token, got {r.status_code}"
    print("[PASS] 2. Unauthenticated and invalid token requests rejected with 401")

    # 3. Verify removed endpoint /api/pairing/session returns 404 unconditionally
    r = requests.get(f"{HTTP_BASE}/api/pairing/session?code=DEFINITELY_INVALID_CODE_999", timeout=5)
    assert r.status_code == 404, f"Expected 404 for removed /api/pairing/session, got {r.status_code}"
    print("[PASS] 3. Removed session endpoint /api/pairing/session returns 404")

    # 4. PAKE Cryptographic Stress: Bad proof injection rejection
    r = requests.post(
        f"{HTTP_BASE}/api/pairing/start",
        headers={"Authorization": f"Bearer {legacy_token}"},
        json={"permission_level": "read", "device_name": "e2e-adv-badproof"},
        timeout=5,
    )
    assert r.status_code == 200
    bad_sess = r.json()
    bad_resp = asyncio.run(do_ws_handshake(HTTP_BASE, bad_sess["code"], bad_proof=True))
    assert bad_resp.get("type") == "error", f"Expected error response on bad proof, got {bad_resp}"
    print(f"[PASS] 4. PAKE bad proof correctly rejected: {bad_resp}")

    # 4b. 5 failed proof attempts locks out and destroys the session
    for _ in range(4):  # Total 5 failed attempts including step 4
        _ = asyncio.run(do_ws_handshake(HTTP_BASE, bad_sess["code"], bad_proof=True))
    try:
        locked_resp = asyncio.run(do_ws_handshake(HTTP_BASE, bad_sess["code"]))
        if isinstance(locked_resp, dict):
            assert locked_resp.get("type") == "error", f"Expected locked out error, got {locked_resp}"
        else:
            assert False, "Expected handshake to fail on locked out session"
    except RuntimeError as e:
        assert "Invalid pairing code or expired session" in str(e) or "locked" in str(e)
    print("[PASS] 4b. Anti-bruteforce: 5 failed attempts destroy session (lockout enforced)")

    # Track paired devices inside try/finally so every paired device (including 4c MITM) is revoked
    created_device_ids = []
    read_token = None
    toggled_shuffle = False

    try:
        # 4c. Tampered server_proof rejection (server creates paired device before client rejects proof)
        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {legacy_token}"},
            json={"permission_level": "read", "device_name": "e2e-adv-mitm"},
            timeout=5,
        )
        assert r.status_code == 200
        mitm_sess = r.json()
        try:
            _ = asyncio.run(do_ws_handshake(HTTP_BASE, mitm_sess["code"], tamper_server_proof=True))
            assert False, "Tampered server_proof must raise ValueError"
        except ValueError as e:
            if getattr(e, "device_id", None):
                created_device_ids.append(e.device_id)
            assert "Server proof verification failed" in str(e)
            print("[PASS] 4c. Mutual authentication: Tampered server_proof rejected by client")

        # 5. Create 'read' paired device
        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {legacy_token}"},
            json={"permission_level": "read", "device_name": "e2e-adv-read"},
            timeout=5,
        )
        assert r.status_code == 200
        read_sess = r.json()
        read_token, read_dev_id, read_perm = asyncio.run(
            do_ws_handshake(HTTP_BASE, read_sess["code"])
        )
        created_device_ids.append(read_dev_id)
        assert read_perm == "read"
        print(f"[PASS] 5. PAKE 'read' pairing handshake succeeded, dev={read_dev_id[:8]}...")

        # 6. Create 'playback' paired device
        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {legacy_token}"},
            json={"permission_level": "playback", "device_name": "e2e-adv-playback"},
            timeout=5,
        )
        assert r.status_code == 200
        play_sess = r.json()
        play_token, play_dev_id, play_perm = asyncio.run(
            do_ws_handshake(HTTP_BASE, play_sess["code"])
        )
        created_device_ids.append(play_dev_id)
        assert play_perm == "playback"
        print(f"[PASS] 6. PAKE 'playback' pairing handshake succeeded, dev={play_dev_id[:8]}...")

        # 6b. Create 'write' paired device and assert it CANNOT call pairing/start (403 Forbidden)
        time.sleep(1.0)
        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {legacy_token}"},
            json={"permission_level": "write", "device_name": "e2e-adv-write"},
            timeout=5,
        )
        assert r.status_code == 200
        write_sess = r.json()
        write_token, write_dev_id, write_perm = asyncio.run(
            do_ws_handshake(HTTP_BASE, write_sess["code"])
        )
        created_device_ids.append(write_dev_id)
        assert write_perm == "write"
        print(f"[PASS] 6b. PAKE 'write' pairing handshake succeeded, dev={write_dev_id[:8]}...")

        r = requests.post(
            f"{HTTP_BASE}/api/pairing/start",
            headers={"Authorization": f"Bearer {write_token}"},
            json={"permission_level": "read", "device_name": "e2e-adv-rogue"},
            timeout=5,
        )
        assert r.status_code == 403, f"Expected 403 for paired token calling pairing/start, got {r.status_code}"
        assert "Only the desktop master server_token may start pairing sessions. Paired device tokens are forbidden." in r.json().get("error", "")
        print("[PASS] 6c. Desktop master token enforcement: Paired write token rejected from pairing/start (403)")

        # 7. Test read-level caller permissions
        r = requests.post(
            f"{HTTP_BASE}/api/command/get_tracks",
            headers={"Authorization": f"Bearer {read_token}"},
            json={},
            timeout=5,
        )
        assert r.status_code == 200, f"get_tracks failed: {r.status_code}"

        r = requests.post(
            f"{HTTP_BASE}/api/command/get_favorite_tracks",
            headers={"Authorization": f"Bearer {read_token}"},
            json={},
            timeout=5,
        )
        assert r.status_code == 200, f"get_favorite_tracks failed: {r.status_code}"

        # Playback command must be rejected with 403 (use non-audible shuffle_toggle, never play!)
        r = requests.post(
            f"{HTTP_BASE}/api/command/send_remote_command",
            headers={"Authorization": f"Bearer {read_token}"},
            json={"command": "shuffle_toggle"},
            timeout=5,
        )
        assert r.status_code == 403, f"Expected 403 for read caller on playback command, got {r.status_code}"
        assert "requires 'playback' permission, have 'read'" in r.json().get("error", "")

        # Write commands must be rejected with 403
        for write_cmd in ["toggle_favorite", "create_playlist", "delete_playlist", "undo_last_agent_action"]:
            r = requests.post(
                f"{HTTP_BASE}/api/command/{write_cmd}",
                headers={"Authorization": f"Bearer {read_token}"},
                json={"trackId": "dummy", "name": "dummy", "id": "dummy"},
                timeout=5,
            )
            assert r.status_code == 403, f"Expected 403 for read caller on '{write_cmd}', got {r.status_code}: {r.text}"
            assert "requires 'write' permission, have 'read'" in r.json().get("error", "")

        # Unexposed command must be rejected with 403
        r = requests.post(
            f"{HTTP_BASE}/api/command/delete_track_permanently",
            headers={"Authorization": f"Bearer {read_token}"},
            json={},
            timeout=5,
        )
        assert r.status_code == 403
        assert "is not exposed over HTTP" in r.json().get("error", "")
        print("[PASS] 7. Read-level permission boundaries enforced across read, playback, write, unexposed")

        # 8. Test parameter spoofing defense
        r = requests.post(
            f"{HTTP_BASE}/api/command/toggle_favorite",
            headers={"Authorization": f"Bearer {read_token}"},
            json={"trackId": "dummy", "_caller_permission": "write"},
            timeout=5,
        )
        assert r.status_code == 403, f"Spoofing attempt bypassed gating! Status: {r.status_code}"
        assert "requires 'write' permission, have 'read'" in r.json().get("error", "")
        print("[PASS] 8. Parameter spoofing (_caller_permission injection) safely neutralized")

        # 9. Test playback-level caller permissions (non-audible shuffle_toggle)
        r = requests.post(
            f"{HTTP_BASE}/api/command/get_tracks",
            headers={"Authorization": f"Bearer {play_token}"},
            json={},
            timeout=5,
        )
        assert r.status_code == 200, f"get_tracks failed for playback: {r.status_code}"

        r = requests.post(
            f"{HTTP_BASE}/api/command/send_remote_command",
            headers={"Authorization": f"Bearer {play_token}"},
            json={"command": "shuffle_toggle"},
            timeout=5,
        )
        assert r.status_code == 200, f"send_remote_command failed for playback: {r.status_code} {r.text}"
        toggled_shuffle = True

        # Write commands must be rejected with 403
        r = requests.post(
            f"{HTTP_BASE}/api/command/toggle_favorite",
            headers={"Authorization": f"Bearer {play_token}"},
            json={"trackId": "dummy"},
            timeout=5,
        )
        assert r.status_code == 403, f"Expected 403 for playback caller on write command, got {r.status_code}"
        assert "requires 'write' permission, have 'playback'" in r.json().get("error", "")

        r = requests.post(
            f"{HTTP_BASE}/api/command/create_playlist",
            headers={"Authorization": f"Bearer {play_token}"},
            json={"name": "test"},
            timeout=5,
        )
        assert r.status_code == 403, f"Expected 403 for playback caller on create_playlist, got {r.status_code}"
        assert "requires 'write' permission, have 'playback'" in r.json().get("error", "")
        print("[PASS] 9. Playback-level permission boundaries enforced (playback permitted, write forbidden)")

    finally:
        # 1. Restore playback state without ever triggering audible play
        print("[*] Restoring playback state...")
        try:
            if toggled_shuffle:
                requests.post(
                    f"{HTTP_BASE}/api/command/send_remote_command",
                    headers={"Authorization": f"Bearer {legacy_token}"},
                    json={"command": "shuffle_toggle"},
                    timeout=5,
                )
            if initial_snapshot:
                requests.post(
                    f"{HTTP_BASE}/api/command/publish_playback_state",
                    headers={"Authorization": f"Bearer {legacy_token}"},
                    json={"snapshot": initial_snapshot},
                    timeout=5,
                )
                if not initial_snapshot.get("is_playing", False):
                    requests.post(
                        f"{HTTP_BASE}/api/command/send_remote_command",
                        headers={"Authorization": f"Bearer {legacy_token}"},
                        json={"command": "pause"},
                        timeout=5,
                    )
            else:
                requests.post(
                    f"{HTTP_BASE}/api/command/publish_playback_state",
                    headers={"Authorization": f"Bearer {legacy_token}"},
                    json={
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
                    timeout=5,
                )
                requests.post(
                    f"{HTTP_BASE}/api/command/send_remote_command",
                    headers={"Authorization": f"Bearer {legacy_token}"},
                    json={"command": "pause"},
                    timeout=5,
                )
        except Exception as e:
            print(f"[*] Warning: error restoring playback state: {e}")

        # 2. Clean ONLY our ephemeral test chat session (never omni-a2a-default-session)
        try:
            requests.post(
                f"{HTTP_BASE}/api/command/delete_chat_session",
                headers={"Authorization": f"Bearer {legacy_token}"},
                json={"sessionId": EPHEMERAL_SESSION_ID},
                timeout=5,
            )
        except Exception:
            pass

        # 3. Cleanup all created devices
        print("[*] Cleaning up test paired devices...")
        for dev_id in created_device_ids:
            try:
                rev = requests.post(
                    f"{HTTP_BASE}/api/command/revoke_paired_device_cmd",
                    headers={"Authorization": f"Bearer {legacy_token}"},
                    json={"id": dev_id},
                    timeout=5,
                )
                print(f"[*] Revocation for {dev_id[:8]}: status {rev.status_code}")
            except Exception as e:
                print(f"[!] Error revoking {dev_id}: {e}")

        # Read-only SQLite hygiene check with timeout=5.0
        db_path = find_live_db_path()
        if db_path:
            conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=5.0)
            try:
                cur = conn.cursor()
                cur.execute("SELECT count(*) FROM paired_devices WHERE name LIKE 'e2e-%'")
                c_paired = cur.fetchone()[0]
                cur.execute("SELECT count(*) FROM devices WHERE device_name LIKE 'e2e-%'")
                c_dev = cur.fetchone()[0]
            finally:
                conn.close()

            assert c_paired == 0, f"Lingering records in paired_devices: {c_paired}"
            assert c_dev == 0, f"Lingering records in devices view: {c_dev}"
            print("[PASS] 10. Database hygiene verified: 0 test records in paired_devices and devices view")

    # 11. Verify token invalidation after revocation
    if read_token:
        r = requests.post(
            f"{HTTP_BASE}/api/command/get_tracks",
            headers={"Authorization": f"Bearer {read_token}"},
            json={},
            timeout=5,
        )
        assert r.status_code == 401, f"Expected 401 for revoked token, got {r.status_code}"
        print("[PASS] 11. Revoked token immediately invalidated (returned 401)")


if __name__ == "__main__":
    sys.exit(main())
