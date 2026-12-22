import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { type AddressInfo, createServer } from 'node:net';

import { expect, test } from 'vitest';

import { expectFree, stop } from '../e2e/servers.ts';

test('a server that a signal ended is already stopped', async () => {
  const server = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)']);
  const exit = once(server, 'exit');
  server.kill();
  await exit;
  expect(server.exitCode).toBeNull();
  await stop(server);
});

test('a port somebody uses is refused by name', async () => {
  const other = createServer().listen(0, '127.0.0.1');
  await once(other, 'listening');
  const { port } = other.address() as AddressInfo;
  const url = `http://127.0.0.1:${String(port)}`;
  await expect(expectFree(url)).rejects.toThrow(`${url} is in use`);
  other.close();
  await once(other, 'close');
  await expectFree(url);
});
