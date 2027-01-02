// Runs the real binary with the demo business on a new database, a mail server
// for its codes, and the built panel on the same origin as the API.

import { type ChildProcess, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

import { preview } from 'vite';

import { receiveMail } from './mail.ts';

/** Another one, and the two ports after it, let several runs share a machine. */
const PORT = Number(process.env.E2E_PORT ?? 4190);

export const PAGES = `http://127.0.0.1:${String(PORT)}`;
const API = `http://127.0.0.1:${String(PORT + 1)}`;
const SMTP_PORT = PORT + 2;

/** Set for the tests, which run in other processes. */
export const files = () => {
  const dir = process.env.PANEL_E2E_DIR;
  if (!dir) throw new Error('the servers did not start');
  return { database: join(dir, 'e2e.db'), mail: join(dir, 'mail'), logs: join(dir, 'logs') };
};

const executable = process.platform === 'win32' ? 'tempro.exe' : 'tempro';
const binary = resolve(
  process.env.TEMPRO_BIN ?? join(import.meta.dirname, '../../../target/debug', executable),
);

function environment() {
  const inherited = Object.entries(process.env).filter(([name]) => !name.startsWith('TEMPRO_'));
  const limits = ['READ_BURST', 'READ_PER_MINUTE', 'WRITE_BURST', 'WRITE_PER_MINUTE'];
  return {
    ...Object.fromEntries(inherited),
    ...Object.fromEntries(limits.map((name) => [`TEMPRO_RATE_LIMIT__${name}`, '1000000'])),
    TEMPRO_DATABASE_URL: `sqlite://${files().database.replaceAll('\\', '/')}?mode=rwc`,
    TEMPRO_LISTEN: new URL(API).host,
    TEMPRO_SEED_DEMO: 'true',
    TEMPRO_PUBLIC_URL: PAGES,
    TEMPRO_SMTP__HOST: '127.0.0.1',
    TEMPRO_SMTP__PORT: String(SMTP_PORT),
    TEMPRO_SMTP__TLS: 'none',
    TEMPRO_SMTP__FROM: 'panel@book.example',
  };
}

/** Otherwise the tests would talk to whatever listens there. */
async function expectFree(url: string) {
  const probe = createServer().listen(Number(new URL(url).port), '127.0.0.1');
  try {
    await once(probe, 'listening');
  } catch (cause) {
    throw new Error(`${url} is in use: stop what listens there or set E2E_PORT`, { cause });
  }
  probe.close();
  await once(probe, 'close');
}

async function stop(server: ChildProcess) {
  if (server.exitCode !== null || server.signalCode !== null) return;
  const stopped = once(server, 'exit');
  server.kill();
  await stopped;
}

async function ready(server: ChildProcess) {
  for (let tries = 0; tries < 150; tries += 1) {
    if (server.exitCode !== null) break;
    const answer = await fetch(`${API}/readyz`).catch(() => null);
    if (answer?.ok) return;
    await sleep(200);
  }
  throw new Error(`the server did not start:\n${readFileSync(files().logs, 'utf8')}`);
}

export default async function start() {
  if (!existsSync(binary)) {
    throw new Error(`${binary} is missing: run "cargo build --bin tempro" or set TEMPRO_BIN`);
  }
  const dir = mkdtempSync(join(tmpdir(), 'tempro-panel-e2e-'));
  process.env.PANEL_E2E_DIR = dir;
  process.env.PANEL_API = API;
  /** What to stop, the last one first. */
  const running: (() => Promise<unknown>)[] = [];
  const cleanUp = async () => {
    for (const end of running.reverse()) await end();
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 10 });
    } catch (error) {
      // Windows may still hold a file. It must not hide why a start failed.
      console.warn(`${dir} was not removed:`, error);
    }
  };
  try {
    mkdirSync(files().mail);
    const mail = await receiveMail(SMTP_PORT, files().mail);
    running.push(() => new Promise((resolve) => mail.close(resolve)));
    await expectFree(API);
    const output = openSync(files().logs, 'w');
    const server = spawn(binary, ['serve'], {
      env: environment(),
      stdio: ['ignore', output, output],
    });
    running.push(() => stop(server));
    await ready(server);
    const port = Number(new URL(PAGES).port);
    const pages = await preview({ preview: { host: '127.0.0.1', port, strictPort: true } });
    running.push(() => pages.close());
  } catch (error) {
    await cleanUp();
    throw error;
  }
  return cleanUp;
}
