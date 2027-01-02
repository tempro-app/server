// A mail server that keeps every message in a file and delivers none. The
// tests run in another process and read the codes there.

import { readdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { createServer, type Server, type Socket } from 'node:net';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const REPLIES: Record<string, string> = {
  EHLO: '250-test\r\n250 8BITMIME',
  DATA: '354 go on',
  QUIT: '221 bye',
};
const END = '\r\n.\r\n';

function converse(socket: Socket, keep: (to: string, message: string) => void) {
  let received = '';
  let to = '';
  let writing = false;
  const say = (reply: string) => socket.write(`${reply}\r\n`);
  socket.setEncoding('utf8');
  socket.on('error', () => socket.destroy());
  socket.on('data', (data: string) => {
    received += data;
    for (;;) {
      const mark = writing ? END : '\r\n';
      const end = received.indexOf(mark);
      if (end < 0) return;
      const text = received.slice(0, end);
      received = received.slice(end + mark.length);
      if (writing) {
        keep(to, text);
        writing = false;
        say('250 kept');
        continue;
      }
      const command = text.slice(0, 4).toUpperCase();
      if (command === 'RCPT') to = /<(.*?)>/.exec(text)?.[1] ?? '';
      writing = command === 'DATA';
      say(REPLIES[command] ?? '250 fine');
      if (command === 'QUIT') socket.end();
    }
  });
  say('220 test');
}

export async function receiveMail(port: number, dir: string): Promise<Server> {
  let count = 0;
  const server = createServer((socket) => {
    converse(socket, (to, message) => {
      count += 1;
      const file = join(dir, String(count).padStart(4, '0'));
      // Named when it is complete: nobody reads half a message.
      writeFileSync(`${file}.part`, `${to}\r\n${message}`);
      renameSync(`${file}.part`, `${file}.eml`);
    });
  });
  await new Promise<void>((resolve, reject) => {
    server.once('error', reject).listen(port, '127.0.0.1', resolve);
  });
  return server;
}

/** The codes sent to an address, the oldest first. */
function codes(dir: string, email: string) {
  const files = readdirSync(dir).filter((name) => name.endsWith('.eml'));
  const messages = files.sort().map((name) => readFileSync(join(dir, name), 'utf8'));
  return messages
    .filter((message) => message.startsWith(`${email}\r\n`))
    .map((message) => /^\s*(\d{6})\s*$/m.exec(message)?.[1] ?? '');
}

/** Waits for the code number `count` sent to an address. */
export async function codeFor(dir: string, email: string, count = 1) {
  for (let tries = 0; tries < 200; tries += 1) {
    const code = codes(dir, email)[count - 1];
    if (code !== undefined) return code;
    await sleep(100);
  }
  throw new Error(`the code number ${String(count)} did not arrive`);
}
