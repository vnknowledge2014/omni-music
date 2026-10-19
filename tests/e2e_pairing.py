#!/usr/bin/env python3
"""End-to-end pairing test for Omni Music remote-agent CLI.

Run against the real desktop app:

    python3 tests/e2e_pairing.py

Run in self-test mode (starts a local mock server):

    python3 tests/e2e_pairing.py --self-test

The self-test exercises the same HTTP + WebSocket flow that `omnimusic pair`
uses, but without needing the desktop app to be open.

Both modes:
  1. Create a pairing session via POST /api/pairing/start.
  2. Look up the session id by short code.
  3. Run the PAKE handshake over WebSocket.
  4. Decrypt the bearer token with AES-GCM.
  5. Probe /api/command/get_tracks (should succeed with read token).
  6. Probe /api/command/toggle_favorite (should fail with 403 for read token).

Affected API:
  - GET /api/health
  - POST /api/pairing/start  (JSON body: {permission_level, device_name?})
  - GET /api/pairing/session?code=...
  - GET /api/pairing/{session_id} (WebSocket PAKE)
  - POST /api/command/get_tracks (read)
  - POST /api/command/toggle_favorite (write, expected 403 for read token)

User instruction: create a runnable end-to-end pairing test in this session.

Requires: websockets, requests, pycryptodome, aiohttp (only for --self-test)
    pip install websockets requests pycryptodome aiohttp
"""

import argparse
import asyncio
import base64
import hashlib
import hmac
import json
import os
import secrets
import sqlite3
import sys
import urllib.parse
import uuid
from typing import Any

import requests
import websockets
import aiohttp.web
from Crypto.Cipher import AES

HOST = os.environ.get("OMNI_HOST", "127.0.0.1")
PORT = int(os.environ.get("OMNI_PORT", "37711"))
HTTP_BASE = f"http://{HOST}:{PORT}"


# ── Crypto helpers (mirror Rust pairing.rs) ───────────────────────────────


def hkdf_sha256(salt: bytes, ikm: bytes, info: bytes, length: int = 32) -> bytes:
    """Minimal HKDF-SHA256 extract-then-expand matching the Rust hkdf crate."""
    prk = hmac.new(salt, ikm, hashlib.sha256).digest()
    okm = b""
    prev = b""
    counter = 1
    while len(okm) < length:
        prev = hmac.new(prk, prev + info + bytes([counter]), hashlib.sha256).digest()
        okm += prev
        counter += 1
    return okm[:length]


def derive_session_key(
    code: str, session_id: str, client_nonce: str, server_nonce: str
) -> bytes:
    info = f"omnimusic-pair-v1|{session_id}|{client_nonce}|{server_nonce}".encode()
    return hkdf_sha256(session_id.encode(), code.encode(), info)


def derive_token_wrap_key(session_key: bytes) -> bytes:
    return hkdf_sha256(b"token-wrap", session_key, b"")


def client_proof(session_key: bytes, session_id: str) -> str:
    mac = hmac.new(
        session_key, b"client" + session_id.encode(), hashlib.sha256
    ).digest()
    return mac.hex()


def aes_gcm_decrypt(key: bytes, nonce: bytes, ciphertext: bytes) -> bytes:
    cipher = AES.new(key, AES.MODE_GCM, nonce=nonce, mac_len=16)
    return cipher.decrypt_and_verify(ciphertext[:-16], ciphertext[-16:])


def aes_gcm_encrypt(key: bytes, nonce: bytes, plaintext: bytes) -> bytes:
    cipher = AES.new(key, AES.MODE_GCM, nonce=nonce, mac_len=16)
    ciphertext, tag = cipher.encrypt_and_digest(plaintext)
    return ciphertext + tag


# ── Client handshake (used by both modes) ─────────────────────────────────


async def ws_handshake(http_base: str, session_id: str, code: str) -> tuple[str, str, str]:
    host_port = http_base.replace("http://", "")
    uri = f"ws://{host_port}/api/pairing/{session_id}"
    async with websockets.connect(uri) as ws:
        client_nonce = str(uuid.uuid4())
        await ws.send(json.dumps({"type": "hello", "client_nonce": client_nonce}))
        challenge = json.loads(await ws.recv())
        server_nonce = challenge["server_nonce"]

        session_key = derive_session_key(code, session_id, client_nonce, server_nonce)
        proof = client_proof(session_key, session_id)
        await ws.send(json.dumps({"type": "proof", "client_proof": proof}))

        wrapped = json.loads(await ws.recv())
        wrap_key = derive_token_wrap_key(session_key)
        ct = base64.b64decode(wrapped["ciphertext"])
        nonce = base64.b64decode(wrapped["nonce"])
        bearer = aes_gcm_decrypt(wrap_key, nonce, ct).decode()
        return bearer, wrapped["device_id"], wrapped["permission_level"]


# ── Real app mode ───────────────────────────────────────────────────────


def find_legacy_token() -> str:
    """Read the desktop app's server token from its data directory."""
    candidates = [
        os.path.expanduser(
            "~/Library/Application Support/com.omnimusic.desktop/server_token"
        ),
        os.path.expanduser("~/.local/share/omni-music/server_token"),
        os.path.expanduser("~/AppData/Roaming/com.omnimusic.desktop/server_token"),
    ]
    for path in candidates:
        if os.path.exists(path):
            return open(path).read().strip()
    raise RuntimeError(
        "Could not find server_token. Open Omni Music once so it creates the token, "
        "or set OMNI_TOKEN explicitly."
    )


def run_app_test(http_base: str) -> int:
    token = os.environ.get("OMNI_TOKEN") or find_legacy_token()
    print(f"[1] Read legacy token: {token[:8]}...")

    device_id = None
    try:
        r = requests.get(f"{http_base}/api/health", timeout=5)
        r.raise_for_status()
        print("[2] /api/health:", r.json())

        r = requests.post(
            f"{http_base}/api/pairing/start",
            headers={"Authorization": f"Bearer {token}"},
            json={"permission_level": "read", "device_name": "e2e-test"},
            timeout=5,
        )
        r.raise_for_status()
        start = r.json()
        session_id, code = start["session_id"], start["code"]
        print(f"[3] Pairing session created: code={code}, id={session_id[:8]}...")

        r = requests.get(
            f"{http_base}/api/pairing/session?code={urllib.parse.quote(code)}",
            timeout=5,
        )
        r.raise_for_status()
        assert r.json()["session_id"] == session_id
        print("[4] Session lookup by code OK")

        bearer, device_id, perm = asyncio.run(
            ws_handshake(http_base, session_id, code)
        )
        print(f"[5] PAKE handshake OK — device_id={device_id[:8]}..., perm={perm}")
        assert perm == "read"

        r = requests.post(
            f"{http_base}/api/command/get_tracks",
            headers={"Authorization": f"Bearer {bearer}"},
            json={},
            timeout=5,
        )
        print(f"[6] get_tracks: {r.status_code}")
        r.raise_for_status()

        r = requests.post(
            f"{http_base}/api/command/toggle_favorite",
            headers={"Authorization": f"Bearer {bearer}"},
            json={"trackId": "nope"},
            timeout=5,
        )
        print(
            f"[7] toggle_favorite (read token): {r.status_code} — {r.json().get('error', '')}"
        )
        assert r.status_code == 403
        assert "requires 'write' permission" in r.json()["error"]

        print("\n✅ End-to-end pairing test passed (real app).")
        return 0
    finally:
        if device_id:
            print(f"[cleanup] Revoking test device {device_id[:8]}...")
            try:
                rev = requests.post(
                    f"{http_base}/api/command/revoke_paired_device_cmd",
                    headers={"Authorization": f"Bearer {token}"},
                    json={"id": device_id},
                    timeout=5,
                )
                if rev.status_code == 200:
                    print("[cleanup] Successfully revoked paired test device via API.")
                else:
                    print(f"[cleanup] API revoke returned status {rev.status_code}: {rev.text}")
            except Exception as e:
                print(f"[cleanup] API revocation request error: {e}")

            db_path = os.path.expanduser(
                "~/Library/Application Support/com.omnimusic.desktop/library.db"
            )
            if os.path.exists(db_path):
                try:
                    conn = sqlite3.connect(db_path)
                    try:
                        cursor = conn.cursor()
                        cursor.execute(
                            "DELETE FROM paired_devices WHERE name = 'e2e-test' OR id = ?",
                            (device_id,),
                        )
                        conn.commit()
                        cursor.execute(
                            "SELECT count(*) FROM paired_devices WHERE name = 'e2e-test'"
                        )
                        count = cursor.fetchone()[0]
                        if count == 0:
                            print("[cleanup] Verified SQLite library.db has 0 'e2e-test' records.")
                        else:
                            print(f"[cleanup] Warning: {count} 'e2e-test' records remain in library.db")
                    finally:
                        conn.close()
                except Exception as e:
                    print(f"[cleanup] SQLite cleanup/verification error: {e}")


# ── Self-test mock server (aiohttp) ──────────────────────────────────────


class MockPairingServer:
    """A tiny server that replicates the desktop pairing endpoints."""

    def __init__(self, port: int):
        self.port = port
        self.legacy_token = str(uuid.uuid4())
        self.sessions: dict[str, dict[str, Any]] = {}  # session_id -> {code, token, perm}

    async def health(self, request):
        return aiohttp.web.json_response({"app": "omni-music-mock", "api": 1})

    async def pairing_start(self, request: aiohttp.web.Request):
        auth = request.headers.get("Authorization", "")
        if not auth.startswith("Bearer ") or auth[7:] != self.legacy_token:
            return aiohttp.web.json_response(
                {"error": "missing or invalid bearer token"}, status=401
            )
        body = await request.json()
        session_id = str(uuid.uuid4())
        code = "".join(
            secrets.choice("0123456789ABCDEFGHJKMNPQRSTVWXYZ") for _ in range(8)
        )
        token = str(uuid.uuid4())
        perm = body.get("permission_level", "read")
        self.sessions[session_id] = {"code": code, "token": token, "perm": perm}
        return aiohttp.web.json_response(
            {"session_id": session_id, "code": code, "expires_in_seconds": 300}
        )

    async def pairing_lookup(self, request: aiohttp.web.Request):
        code = request.query.get("code", "")
        for sid, data in self.sessions.items():
            if data["code"].lower() == code.lower():
                return aiohttp.web.json_response({"session_id": sid})
        return aiohttp.web.json_response(
            {"error": "unknown or expired pairing code"}, status=404
        )

    async def pairing_ws(self, request: aiohttp.web.Request):
        session_id = request.match_info["session_id"]
        session = self.sessions.get(session_id)
        if not session:
            return aiohttp.web.Response(status=404)

        ws = aiohttp.web.WebSocketResponse()
        await ws.prepare(request)

        try:
            hello = json.loads((await ws.receive_str()).strip())
            client_nonce = hello["client_nonce"]
            server_nonce = str(uuid.uuid4())
            await ws.send_str(json.dumps({"server_nonce": server_nonce}))

            proof_msg = json.loads((await ws.receive_str()).strip())
            proof_hex = proof_msg["client_proof"]

            session_key = derive_session_key(
                session["code"], session_id, client_nonce, server_nonce
            )
            expected = client_proof(session_key, session_id)
            if not hmac.compare_digest(expected, proof_hex):
                await ws.send_str(json.dumps({"type": "error", "message": "bad proof"}))
                return ws

            wrap_key = derive_token_wrap_key(session_key)
            nonce = secrets.token_bytes(12)
            ct = aes_gcm_encrypt(wrap_key, nonce, session["token"].encode())
            await ws.send_str(
                json.dumps(
                    {
                        "type": "wrapped_token",
                        "ciphertext": base64.b64encode(ct).decode(),
                        "nonce": base64.b64encode(nonce).decode(),
                        "device_id": str(uuid.uuid4()),
                        "permission_level": session["perm"],
                    }
                )
            )
            # Give client a moment before closing.
            await asyncio.sleep(0.3)
        finally:
            await ws.close()
        return ws

    async def command(self, request: aiohttp.web.Request):
        cmd = request.match_info["cmd"]
        auth = request.headers.get("Authorization", "")
        if not auth.startswith("Bearer "):
            return aiohttp.web.json_response(
                {"error": "missing or invalid bearer token"}, status=401
            )
        provided = auth[7:]
        perm = None
        # Legacy token => write
        if provided == self.legacy_token:
            perm = "write"
        else:
            for data in self.sessions.values():
                if data["token"] == provided:
                    perm = data["perm"]
                    break
        if perm is None:
            return aiohttp.web.json_response(
                {"error": "missing or invalid bearer token"}, status=401
            )
        if cmd in ("get_tracks",):
            return aiohttp.web.json_response([])
        if cmd == "toggle_favorite":
            if perm != "write":
                return aiohttp.web.json_response(
                    {
                        "error": f"command '{cmd}' requires 'write' permission, have '{perm}'"
                    },
                    status=403,
                )
            return aiohttp.web.json_response({"ok": True})
        if cmd == "revoke_paired_device_cmd":
            if perm != "write":
                return aiohttp.web.json_response(
                    {
                        "error": f"command '{cmd}' requires 'write' permission, have '{perm}'"
                    },
                    status=403,
                )
            return aiohttp.web.json_response({"ok": True})
        return aiohttp.web.json_response({"error": "not implemented"}, status=400)

    async def build_app(self):
        app = aiohttp.web.Application()
        app.router.add_get("/api/health", self.health)
        app.router.add_post("/api/pairing/start", self.pairing_start)
        app.router.add_get("/api/pairing/session", self.pairing_lookup)
        app.router.add_get("/api/pairing/{session_id}", self.pairing_ws)
        app.router.add_post("/api/command/{cmd}", self.command)
        return app


def run_self_test() -> int:
    async def main():
        server = MockPairingServer(PORT)
        app = await server.build_app()
        runner = aiohttp.web.AppRunner(app)
        await runner.setup()
        site = aiohttp.web.TCPSite(runner, HOST, PORT)
        await site.start()
        print(f"[mock] listening on {HTTP_BASE}, legacy token: {server.legacy_token[:8]}...")

        os.environ["OMNI_TOKEN"] = server.legacy_token
        loop = asyncio.get_running_loop()
        try:
            return await loop.run_in_executor(None, run_app_test, HTTP_BASE)
        finally:
            await runner.cleanup()

    return asyncio.run(main())


# ── Entry point ──────────────────────────────────────────────────────────


def main() -> int:
    parser = argparse.ArgumentParser(description="Omni Music pairing E2E test")
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Start a local mock server and test against it",
    )
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()
    return run_app_test(HTTP_BASE)


if __name__ == "__main__":
    sys.exit(main())
