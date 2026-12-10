#!/usr/bin/env python3
"""End-to-end pairing test for Omni Music remote-agent CLI.

Run against the real desktop app:

    python3 tests/e2e_pairing.py

Run in self-test mode (starts a local mock server; never touches library.db):

    OMNI_DISABLE_KEYCHAIN=1 OMNI_PORT=38712 python3 tests/e2e_pairing.py --self-test

Both modes:
  1. Create a pairing session via POST /api/pairing/start.
  2. Verify removed legacy endpoint GET /api/pairing/session returns 404.
  3. Run the zero-cleartext PAKE v2 mutual-auth handshake over WS /api/pairing/ws
     (including hyphenated code normalization).
  4. Verify server_proof and decrypt the bearer token with AES-256-GCM.
  5. Probe POST /graphql getTracks (should succeed with read token).
  6. Probe POST /graphql toggleFavorite (should fail with 403 GAP_FORBIDDEN for read token).
  7. Verify deleted legacy endpoints (/api/command/*, /api/events, /api/ag-ui/chat) return 404 JSON.
"""

import argparse
import asyncio
import base64
import glob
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

for _venv_site in glob.glob(
    os.path.join(os.path.dirname(__file__), "..", ".venv-test", "lib", "python*", "site-packages")
):
    if _venv_site not in sys.path:
        sys.path.insert(0, _venv_site)

import aiohttp.web
import requests
import websockets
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
    code: str, client_nonce: str, server_nonce: str
) -> bytes:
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


def aes_gcm_encrypt(key: bytes, nonce: bytes, plaintext: bytes) -> bytes:
    cipher = AES.new(key, AES.MODE_GCM, nonce=nonce, mac_len=16)
    ciphertext, tag = cipher.encrypt_and_digest(plaintext)
    return ciphertext + tag


# ── Client handshake (used by both modes) ─────────────────────────────────


async def ws_handshake(http_base: str, code: str) -> tuple[str, str, str]:
    host_port = http_base.replace("http://", "")
    uri = f"ws://{host_port}/api/pairing/ws"
    async with websockets.connect(uri) as ws:
        client_nonce = str(uuid.uuid4())
        await ws.send(json.dumps({"type": "hello", "client_nonce": client_nonce}))
        challenge = json.loads(await ws.recv())
        server_nonce = challenge["server_nonce"]

        session_key = derive_session_key(code, client_nonce, server_nonce)
        proof = client_proof(session_key)
        await ws.send(json.dumps({"type": "proof", "client_proof": proof}))

        wrapped = json.loads(await ws.recv())
        if wrapped.get("type") == "error":
            raise RuntimeError(f"PAKE handshake error from server: {wrapped.get('message')}")

        # Mutual authentication verification
        expected_server_proof = server_proof(session_key)
        received_server_proof = wrapped.get("server_proof", "")
        if not hmac.compare_digest(expected_server_proof, received_server_proof):
            raise ValueError(
                f"Server proof mismatch! Expected {expected_server_proof}, got {received_server_proof}"
            )

        wrap_key = derive_token_wrap_key(session_key)
        ct = base64.b64decode(wrapped["ciphertext"])
        nonce = base64.b64decode(wrapped["nonce"])
        bearer = aes_gcm_decrypt(wrap_key, nonce, ct).decode()
        return bearer, wrapped["device_id"], wrapped["permission_level"]


# ── Real app & self-test runner ───────────────────────────────────────────


def find_legacy_token() -> str:
    """Read the desktop app's server token from env or its cross-platform data directory."""
    env_tok = (os.environ.get("OMNI_SERVER_TOKEN") or os.environ.get("OMNI_TOKEN") or "").strip()
    if env_tok:
        return env_tok

    candidates = []
    if os.environ.get("XDG_DATA_HOME"):
        candidates.append(
            os.path.join(os.environ["XDG_DATA_HOME"], "com.omnimusic.desktop", "server_token")
        )
    candidates.extend([
        os.path.expanduser(
            "~/Library/Application Support/com.omnimusic.desktop/server_token"
        ),
        os.path.expanduser("~/.local/share/com.omnimusic.desktop/server_token"),
        os.path.expanduser("~/AppData/Roaming/com.omnimusic.desktop/server_token"),
    ])
    for path in candidates:
        if os.path.exists(path):
            with open(path, "r", encoding="utf-8") as f:
                val = f.read().strip()
                if val:
                    return val
    raise RuntimeError(
        "Could not find server_token. Open Omni Music once so it creates the token, "
        "or set OMNI_SERVER_TOKEN / OMNI_TOKEN explicitly."
    )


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


def run_app_test(
    http_base: str,
    *,
    is_self_test: bool = False,
    token_override: str | None = None,
) -> int:
    token = token_override or find_legacy_token()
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
        assert r.status_code == 404, f"Removed endpoint /api/pairing/session must return 404, got {r.status_code}"
        print("[4] Removed session lookup endpoint /api/pairing/session returns 404 OK")

        # Pass hyphenated display format (XXXX-XXXX) to verify hyphen-stripping normalization
        clean = code.strip().replace("-", "")
        hyphenated_code = f"{clean[:4]}-{clean[4:]}" if len(clean) == 8 else code
        bearer, device_id, perm = asyncio.run(
            ws_handshake(http_base, hyphenated_code)
        )
        print(f"[5] PAKE v2 handshake OK — device_id={device_id[:8]}..., perm={perm}")
        assert perm == "read"

        for method, path in (
            ("POST", "/api/command/get_tracks"),
            ("GET", "/api/events"),
            ("POST", "/api/ag-ui/chat"),
        ):
            r_dead = requests.request(
                method,
                f"{http_base}{path}",
                headers={"Authorization": f"Bearer {bearer}"},
                json={} if method == "POST" else None,
                timeout=5,
            )
            assert r_dead.status_code == 404, (
                f"Removed legacy endpoint {method} {path} must return 404, got {r_dead.status_code}: {r_dead.text}"
            )
            assert "application/json" in r_dead.headers.get("Content-Type", "").lower(), (
                f"Expected JSON 404 on {method} {path}, got {r_dead.headers.get('Content-Type')}"
            )

        r = requests.post(
            f"{http_base}/graphql?op=get_tracks",
            headers={
                "Authorization": f"Bearer {bearer}",
                "Accept": "application/graphql-response+json, application/json",
            },
            json={
                "operationName": "get_tracks",
                "query": "query get_tracks { res: getTracks { id title } }",
                "variables": {},
            },
            timeout=5,
        )
        print(f"[6] GAP getTracks: {r.status_code}")
        r.raise_for_status()
        env_tracks = r.json()
        assert not env_tracks.get("errors"), f"Unexpected GraphQL errors: {env_tracks}"

        r = requests.post(
            f"{http_base}/graphql?op=toggle_favorite",
            headers={
                "Authorization": f"Bearer {bearer}",
                "Accept": "application/graphql-response+json, application/json",
                "Idempotency-Key": str(uuid.uuid4()),
            },
            json={
                "operationName": "toggle_favorite",
                "query": "mutation toggle_favorite($trackId: ID) { res: toggleFavorite(trackId: $trackId) }",
                "variables": {"trackId": "nope"},
            },
            timeout=5,
        )
        err_json = r.json()
        err_list = err_json.get("errors") or [] if isinstance(err_json, dict) else []
        err_msgs = " | ".join(
            e.get("message", "") for e in err_list if isinstance(e, dict)
        )
        err_codes = {
            ((e or {}).get("extensions") or {}).get("code", "")
            for e in err_list
            if isinstance(e, dict)
        } - {""}
        print(f"[7] toggleFavorite (read token): {r.status_code} ({sorted(err_codes)}) — {err_msgs}")
        assert r.status_code in (400, 403), f"Expected 403/400 on forbidden mutation, got {r.status_code}: {r.text}"
        assert bool(err_codes & {"GAP_FORBIDDEN", "GAP_UNKNOWN_FIELD"}) or "denied" in err_msgs.lower()

        mode_label = "self-test mock server" if is_self_test else "real app"
        print(f"\n✅ End-to-end pairing test passed ({mode_label}).")
        return 0
    finally:
        if device_id:
            print(f"[cleanup] Revoking test device {device_id[:8]}...")
            api_revoked = False
            try:
                rev = requests.post(
                    f"{http_base}/graphql?op=revoke_paired_device_cmd",
                    headers={
                        "Authorization": f"Bearer {token}",
                        "Accept": "application/graphql-response+json, application/json",
                        "Idempotency-Key": str(uuid.uuid4()),
                    },
                    json={
                        "operationName": "revoke_paired_device_cmd",
                        "query": "mutation revoke_paired_device_cmd($id: ID!) { res: revokePairedDeviceCmd(id: $id) { ok id } }",
                        "variables": {"id": device_id},
                    },
                    timeout=5,
                )
                if rev.status_code == 200 and not rev.json().get("errors"):
                    api_revoked = True
                    print("[cleanup] Successfully revoked paired test device via GAP.")
                else:
                    print(f"[cleanup] API revoke returned status {rev.status_code}: {rev.text}")
            except Exception as e:
                print(f"[cleanup] API revocation request error: {e}")

            # CRITICAL: Never touch live library.db during --self-test!
            if not is_self_test:
                db_path = find_live_db_path()
                if db_path:
                    try:
                        if not api_revoked:
                            conn = sqlite3.connect(db_path, timeout=5.0)
                            try:
                                cursor = conn.cursor()
                                cursor.execute(
                                    "DELETE FROM paired_devices WHERE name = 'e2e-test' OR id = ?",
                                    (device_id,),
                                )
                                conn.commit()
                            finally:
                                conn.close()
                        conn_ro = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True, timeout=5.0)
                        try:
                            cursor = conn_ro.cursor()
                            cursor.execute(
                                "SELECT count(*) FROM paired_devices WHERE name = 'e2e-test' OR id = ?",
                                (device_id,),
                            )
                            count = cursor.fetchone()[0]
                            if count == 0:
                                print("[cleanup] Verified SQLite library.db has 0 'e2e-test' records.")
                            else:
                                print(f"[cleanup] Warning: {count} 'e2e-test' records remain in library.db")
                        finally:
                            conn_ro.close()
                    except Exception as e:
                        print(f"[cleanup] SQLite cleanup/verification error: {e}")


# ── Self-test mock server (aiohttp) ──────────────────────────────────────


class MockPairingServer:
    """A tiny server that replicates the desktop pairing endpoints."""

    def __init__(self, port: int):
        self.port = port
        self.legacy_token = str(uuid.uuid4())
        self.sessions: dict[str, dict[str, Any]] = {}  # session_id -> {code, token, perm}
        self.issued_tokens: dict[str, dict[str, Any]] = {}  # token -> {"perm": perm, "device_id": device_id}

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
        return aiohttp.web.json_response(
            {"error": "Endpoint removed in PAKE v2; connect to /api/pairing/ws directly"},
            status=404,
        )

    async def pairing_ws(self, request: aiohttp.web.Request):
        ws = aiohttp.web.WebSocketResponse()
        await ws.prepare(request)

        try:
            hello = json.loads((await ws.receive_str()).strip())
            if set(hello.keys()) != {"type", "client_nonce"} or hello.get("type") != "hello":
                await ws.send_str(json.dumps({"type": "error", "message": "invalid hello"}))
                return ws
            client_nonce = hello["client_nonce"]
            server_nonce = str(uuid.uuid4())
            await ws.send_str(json.dumps({"type": "challenge", "server_nonce": server_nonce}))

            proof_msg = json.loads((await ws.receive_str()).strip())
            if set(proof_msg.keys()) != {"type", "client_proof"} or proof_msg.get("type") != "proof":
                await ws.send_str(json.dumps({"type": "error", "message": "invalid proof message"}))
                return ws
            proof_hex = proof_msg["client_proof"]

            matched_session = None
            matched_key = None
            device_id = str(uuid.uuid4())
            for sid, sdata in list(self.sessions.items()):
                s_key = derive_session_key(sdata["code"], client_nonce, server_nonce)
                expected_proof = client_proof(s_key)
                if hmac.compare_digest(expected_proof, proof_hex):
                    matched_session = sdata
                    matched_key = s_key
                    self.issued_tokens[sdata["token"]] = {
                        "perm": sdata["perm"],
                        "device_id": device_id,
                    }
                    del self.sessions[sid]
                    break

            if matched_session is None:
                await ws.send_str(json.dumps({"type": "error", "message": "bad proof"}))
                return ws

            wrap_key = derive_token_wrap_key(matched_key)
            nonce = secrets.token_bytes(12)
            ct = aes_gcm_encrypt(wrap_key, nonce, matched_session["token"].encode())
            s_proof = server_proof(matched_key)
            await ws.send_str(
                json.dumps(
                    {
                        "type": "wrapped_token",
                        "ciphertext": base64.b64encode(ct).decode(),
                        "nonce": base64.b64encode(nonce).decode(),
                        "device_id": device_id,
                        "permission_level": matched_session["perm"],
                        "server_proof": s_proof,
                    }
                )
            )
            # Give client a moment before closing.
            await asyncio.sleep(0.2)
        finally:
            await ws.close()
        return ws

    async def legacy_gone(self, _request: aiohttp.web.Request):
        return aiohttp.web.json_response({"error": "Not Found"}, status=404)

    async def graphql(self, request: aiohttp.web.Request):
        auth = request.headers.get("Authorization", "")
        if not auth.startswith("Bearer "):
            return aiohttp.web.json_response(
                {"error": "missing or invalid bearer token"}, status=401
            )
        provided = auth[7:]
        perm = None
        if provided == self.legacy_token:
            perm = "write"
        elif provided in self.issued_tokens:
            perm = self.issued_tokens[provided]["perm"]
        else:
            for data in self.sessions.values():
                if data["token"] == provided:
                    perm = data["perm"]
                    break
        if perm is None:
            return aiohttp.web.json_response(
                {"error": "missing or invalid bearer token"}, status=401
            )
        payload = await request.json()
        op = payload.get("operationName") or request.query.get("op") or ""
        query_str = payload.get("query") or ""
        variables = payload.get("variables") or {}
        if op == "get_tracks" or "getTracks" in query_str:
            return aiohttp.web.json_response({"data": {"res": []}, "errors": []})
        if op == "toggle_favorite" or "toggleFavorite" in query_str:
            if perm != "write":
                return aiohttp.web.json_response(
                    {
                        "data": None,
                        "errors": [
                            {
                                "message": "Cedar policy denied toggleFavorite (requires write permission)",
                                "extensions": {"code": "GAP_FORBIDDEN"},
                            }
                        ],
                    },
                    status=403,
                )
            return aiohttp.web.json_response({"data": {"res": True}, "errors": []})
        if op == "revoke_paired_device_cmd" or "revokePairedDeviceCmd" in query_str:
            if perm != "write":
                return aiohttp.web.json_response(
                    {
                        "data": None,
                        "errors": [
                            {
                                "message": "Cedar policy denied revokePairedDeviceCmd",
                                "extensions": {"code": "GAP_FORBIDDEN"},
                            }
                        ],
                    },
                    status=403,
                )
            dev_id = variables.get("id")
            self.issued_tokens = {
                t: d for t, d in self.issued_tokens.items() if d.get("device_id") != dev_id
            }
            return aiohttp.web.json_response(
                {"data": {"res": {"ok": True, "id": dev_id}}, "errors": []}
            )
        return aiohttp.web.json_response({"error": "not implemented"}, status=400)

    async def build_app(self):
        app = aiohttp.web.Application()
        app.router.add_get("/api/health", self.health)
        app.router.add_post("/api/pairing/start", self.pairing_start)
        app.router.add_get("/api/pairing/session", self.pairing_lookup)
        app.router.add_get("/api/pairing/ws", self.pairing_ws)
        app.router.add_post("/graphql", self.graphql)
        app.router.add_post("/api/command/{cmd}", self.legacy_gone)
        app.router.add_get("/api/events", self.legacy_gone)
        app.router.add_post("/api/ag-ui/chat", self.legacy_gone)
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

        loop = asyncio.get_running_loop()
        try:
            return await loop.run_in_executor(
                None,
                lambda: run_app_test(
                    HTTP_BASE,
                    is_self_test=True,
                    token_override=server.legacy_token,
                ),
            )
        finally:
            await runner.cleanup()

    return asyncio.run(main())


# ── Entry point ──────────────────────────────────────────────────────────


def main() -> int:
    parser = argparse.ArgumentParser(description="Omni Music pairing E2E test")
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Start a local mock server and test against it (never touches library.db)",
    )
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()
    return run_app_test(HTTP_BASE, is_self_test=False)


if __name__ == "__main__":
    sys.exit(main())
