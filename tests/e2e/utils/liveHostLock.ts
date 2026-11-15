import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const LIVE_HOST_LOCK_DIR = path.join(os.tmpdir(), 'omni-music-e2e-web-host.lock');

function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err: any) {
    return err?.code === 'EPERM';
  }
}

function tryReclaimStaleLock(): boolean {
  try {
    const stat = fs.statSync(LIVE_HOST_LOCK_DIR);
    const ageMs = Date.now() - stat.mtimeMs;
    if (ageMs > 180_000) {
      fs.rmSync(LIVE_HOST_LOCK_DIR, { recursive: true, force: true });
      return true;
    }
    const ownerPath = path.join(LIVE_HOST_LOCK_DIR, 'owner.json');
    if (ageMs > 5_000 && fs.existsSync(ownerPath)) {
      const owner = JSON.parse(fs.readFileSync(ownerPath, 'utf8'));
      if (owner?.pid && !isPidAlive(Number(owner.pid))) {
        fs.rmSync(LIVE_HOST_LOCK_DIR, { recursive: true, force: true });
        return true;
      }
    }
  } catch {
    // Lock disappeared or could not be inspected; caller retries.
  }
  return false;
}

/**
 * Coordinates cross-worker access to the single live desktop backend on :37711
 * across Chromium/WebKit projects and multiple Playwright spec files.
 */
export async function acquireLiveHostLock(timeoutMs = 180_000): Promise<() => void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      fs.mkdirSync(LIVE_HOST_LOCK_DIR);
      try {
        fs.writeFileSync(
          path.join(LIVE_HOST_LOCK_DIR, 'owner.json'),
          JSON.stringify({ pid: process.pid, createdAt: Date.now() }),
        );
      } catch {}
      let released = false;
      return () => {
        if (released) return;
        released = true;
        try {
          fs.rmSync(LIVE_HOST_LOCK_DIR, { recursive: true, force: true });
        } catch {}
      };
    } catch (err: any) {
      if (err?.code !== 'EEXIST') throw err;
      if (tryReclaimStaleLock()) continue;
      await new Promise((r) => setTimeout(r, 150));
    }
  }
  throw new Error('Timed out waiting for shared live-daemon Playwright lock');
}
