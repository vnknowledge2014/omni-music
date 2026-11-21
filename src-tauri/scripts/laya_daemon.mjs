#!/usr/bin/env node
/**
 * Local System-1 ONNX Decision Server powered by `@receptron/laya` (convaiinnovations/laya, 421M).
 *
 * Exposes a Jev / OpenJev-compatible HTTP API on `http://127.0.0.1:8788`:
 *   - GET  /health        -> { status: "ok", engine: "@receptron/laya", loaded: boolean }
 *   - POST /v1/systemone  -> { answers: { ... }, backend: "@receptron/laya", latency_ms: number }
 *
 * Prerequisites (one-time):
 *   npm install --no-save @receptron/laya
 *
 * Usage:
 *   OMNI_SYSTEM_ONE_URL=http://127.0.0.1:8788/v1/systemone node src-tauri/scripts/laya_daemon.mjs
 */

import http from "node:http";
import { pathToFileURL } from "node:url";

const PORT = Number(process.env.OMNI_LAYA_PORT || 8788);
const HOST = process.env.OMNI_LAYA_HOST || "127.0.0.1";
const PARENT_PID = Number(process.env.OMNI_PARENT_PID || 0);
const MAX_BODY_BYTES = 64 * 1024;
const LAYA_SPECIFIER = process.env.OMNI_LAYA_ENTRY
  ? pathToFileURL(process.env.OMNI_LAYA_ENTRY).href
  : "@receptron/laya";

if (Number.isInteger(PARENT_PID) && PARENT_PID > 0) {
  setInterval(() => {
    try {
      process.kill(PARENT_PID, 0);
    } catch (err) {
      if (err && err.code !== "EPERM") {
        process.exit(0);
      }
    }
  }, 5000).unref();
}

// Fail fast before binding the HTTP port if `@receptron/laya` is not installed.
const { Laya } = await import(LAYA_SPECIFIER);

let layaInstance = null;
let layaLoadingPromise = null;

async function getLaya() {
  if (layaInstance) return layaInstance;
  if (layaLoadingPromise) return layaLoadingPromise;
  layaLoadingPromise = (async () => {
    try {
      console.log("[laya-daemon] Loading convaiinnovations/laya ONNX bundle...");
      const loaded = await Laya.load({
        modelDir: process.env.OMNI_LAYA_MODEL_DIR || undefined,
        onProgress: (file, done, total) => {
          if (total > 0 && done === total) {
            console.log(`[laya-daemon] Downloaded ${file} (${(total / 1e6).toFixed(1)} MB)`);
          }
        },
      });
      layaInstance = loaded;
      console.log(`[laya-daemon] Model ready from ${loaded.modelDir}`);
      return loaded;
    } finally {
      layaLoadingPromise = null;
    }
  })();
  return layaLoadingPromise;
}

const server = http.createServer(async (req, res) => {
  res.setHeader("Content-Type", "application/json; charset=utf-8");
  const reqPath = new URL(req.url || "/", "http://localhost").pathname;

  if (req.method === "GET" && (reqPath === "/health" || reqPath === "/v1/health")) {
    res.writeHead(200);
    res.end(
      JSON.stringify({
        status: "ok",
        engine: "@receptron/laya",
        loaded: Boolean(layaInstance),
      }),
    );
    return;
  }

  if (
    req.method === "POST" &&
    (reqPath === "/v1/systemone" || reqPath === "/systemone" || reqPath === "/systemOne")
  ) {
    const chunks = [];
    let totalBytes = 0;
    try {
      for await (const chunk of req) {
        const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        totalBytes += buf.length;
        if (totalBytes > MAX_BODY_BYTES) {
          res.writeHead(413);
          res.end(JSON.stringify({ error: "Payload too large" }));
          req.destroy();
          return;
        }
        chunks.push(buf);
      }
      const rawBody = Buffer.concat(chunks).toString("utf8");
      const payload = JSON.parse(rawBody || "{}");
      const laya = await getLaya();
      const t0 = performance.now();
      const answers = await laya.systemOne(payload.state ?? "", payload.questions ?? {});
      const latencyMs = Math.round(performance.now() - t0);
      res.writeHead(200);
      res.end(
        JSON.stringify({
          answers,
          backend: "@receptron/laya",
          latency_ms: latencyMs,
        }),
      );
    } catch (err) {
      if (!res.headersSent) {
        res.writeHead(500);
        res.end(
          JSON.stringify({
            error: err instanceof Error ? err.message : String(err),
          }),
        );
      }
    }
    return;
  }

  res.writeHead(404);
  res.end(JSON.stringify({ error: "Not found" }));
});

server.listen(PORT, HOST, () => {
  console.log(`[laya-daemon] Listening on http://${HOST}:${PORT}/v1/systemone`);
});
