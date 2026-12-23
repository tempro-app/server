// Runs the real binary with the demo business, each on a new database.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, openSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';

/** Another one, and the port after it, let several runs share a machine. */
const PORT = Number(process.env.E2E_PORT ?? 4180);

/** The demo business as it is, on a server that sends emails. */
export const SPANISH = `http://127.0.0.1:${String(PORT)}`;
/** The same in English, with prices in yen, verified bookings and no emails. */
export const VERIFIED = `http://127.0.0.1:${String(PORT + 1)}`;

/** Published by Cloudflare: the widget always passes. */
export const SITE_KEY = '1x00000000000000000000AA';

/** Nothing listens there: the emails wait, and never leave. */
const MAIL = {
  TEMPRO_PUBLIC_URL: SPANISH,
  TEMPRO_SMTP__HOST: '127.0.0.1',
  TEMPRO_SMTP__PORT: '1',
  TEMPRO_SMTP__TLS: 'none',
  TEMPRO_SMTP__FROM: 'bookings@book.example',
};

const executable = process.platform === 'win32' ? 'tempro.exe' : 'tempro';
const binary = resolve(
  process.env.TEMPRO_BIN ?? join(import.meta.dirname, '../../../target/debug', executable),
);

function environment(url: string, dir: string, more: Record<string, string>) {
  const inherited = Object.entries(process.env).filter(([name]) => !name.startsWith('TEMPRO_'));
  const limits = ['READ_BURST', 'READ_PER_MINUTE', 'WRITE_BURST', 'WRITE_PER_MINUTE'];
  return {
    ...Object.fromEntries(inherited),
    ...Object.fromEntries(limits.map((name) => [`TEMPRO_RATE_LIMIT__${name}`, '1000000'])),
    TEMPRO_DATABASE_URL: `sqlite://${join(dir, 'e2e.db').replaceAll('\\', '/')}?mode=rwc`,
    TEMPRO_LISTEN: new URL(url).host,
    ...more,
  };
}

/** Otherwise the tests would talk to whatever listens there. */
export async function expectFree(url: string) {
  const probe = createServer().listen(Number(new URL(url).port), '127.0.0.1');
  try {
    await once(probe, 'listening');
  } catch (cause) {
    throw new Error(`${url} is in use: stop what listens there or set E2E_PORT`, { cause });
  }
  probe.close();
  await once(probe, 'close');
}

async function serve(url: string, dir: string, more: Record<string, string> = {}) {
  await expectFree(url);
  const env = environment(url, dir, more);
  const logs = join(dir, 'logs');
  const output = openSync(logs, 'w');
  const server = spawn(binary, ['serve'], { env, stdio: ['ignore', output, output] });
  for (let tries = 0; tries < 150; tries += 1) {
    if (server.exitCode !== null) break;
    const ready = await fetch(`${url}/readyz`).catch(() => null);
    if (ready?.ok) return server;
    await sleep(200);
  }
  server.kill();
  throw new Error(`the server did not start:\n${readFileSync(logs, 'utf8')}`);
}

export async function stop(server: ChildProcess) {
  if (server.exitCode !== null || server.signalCode !== null) return;
  const stopped = new Promise((resolve) => server.once('exit', resolve));
  server.kill();
  await stopped;
}

export default async function start() {
  if (!existsSync(binary)) {
    throw new Error(`${binary} is missing: run "cargo build --bin tempro" or set TEMPRO_BIN`);
  }
  const dirs = [1, 2].map(() => mkdtempSync(join(tmpdir(), 'tempro-e2e-')));
  const [spanish = '', verified = ''] = dirs;
  const servers: ChildProcess[] = [];
  const cleanUp = async () => {
    await Promise.all(servers.map(stop));
    for (const dir of dirs) {
      try {
        rmSync(dir, { recursive: true, force: true, maxRetries: 10 });
      } catch (error) {
        // Windows may still hold a file. It must not hide why a start failed.
        console.warn(`${dir} was not removed:`, error);
      }
    }
  };
  try {
    servers.push(await serve(SPANISH, spanish, { TEMPRO_SEED_DEMO: 'true', ...MAIL }));
    execFileSync(binary, ['seed-demo'], {
      env: environment(VERIFIED, verified, {}),
      stdio: 'ignore',
    });
    const database = new DatabaseSync(join(verified, 'e2e.db'));
    database.exec("UPDATE business_settings SET locale = 'en-GB', currency = 'JPY'");
    database.close();
    servers.push(
      await serve(VERIFIED, verified, {
        TEMPRO_TURNSTILE__SITE_KEY: SITE_KEY,
        TEMPRO_TURNSTILE__SECRET_KEY: '1x0000000000000000000000000000000AA',
      }),
    );
  } catch (error) {
    await cleanUp();
    throw error;
  }
  return cleanUp;
}
