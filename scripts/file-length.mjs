// Fails when a source file (tracked or new, not ignored) is longer than MAX_LINES.
//
// FROZEN lists files that were already over the limit when the rule was added:
// each may keep at most its recorded size and must not grow. Once one drops to
// MAX_LINES or below, remove it from FROZEN (the check fails until you do, so
// the exception cannot linger). Never add new entries: split the file instead.
//
// Usage: node scripts/file-length.mjs

import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const MAX_LINES = 600;

export const FROZEN = {
  'crates/core/src/availability/tests.rs': 1076,
  'crates/storage/tests/postgres.rs': 651,
  'crates/storage/src/engine.rs': 763,
};

const EXTENSIONS = /\.(rs|ts|tsx|js|jsx|mjs|cjs|sql)$/;

export function countLines(text) {
  if (text === '') return 0;
  const lines = text.split('\n').length;
  return text.endsWith('\n') ? lines - 1 : lines;
}

// files: [{ path, lines }]. Returns one message per problem, empty when fine.
export function findViolations(files, max = MAX_LINES, frozen = FROZEN) {
  const problems = [];
  const seen = new Set();
  for (const { path, lines } of files) {
    const cap = frozen[path];
    if (cap === undefined) {
      if (lines > max) problems.push(`${path}: ${lines} lines (limit ${max}); split it`);
      continue;
    }
    seen.add(path);
    if (lines > cap) {
      problems.push(`${path}: ${lines} lines, frozen at ${cap}; it must not grow, split it`);
    } else if (lines <= max) {
      problems.push(`${path}: ${lines} lines, now within the limit; remove it from FROZEN`);
    }
  }
  for (const path of Object.keys(frozen)) {
    if (!seen.has(path)) problems.push(`${path}: listed in FROZEN but not found; remove it`);
  }
  return problems;
}

// Tracked files plus new ones not yet added (both minus .gitignore), skipping
// files deleted from the working tree but not yet from the index.
function sourceFiles(root) {
  const args = ['ls-files', '-z', '--cached', '--others', '--exclude-standard'];
  const out = execFileSync('git', args, { cwd: root, encoding: 'utf8' });
  return [...new Set(out.split('\0'))]
    .filter((path) => EXTENSIONS.test(path) && existsSync(`${root}/${path}`))
    .map((path) => ({ path, lines: countLines(readFileSync(`${root}/${path}`, 'utf8')) }));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL('..', import.meta.url));
  const problems = findViolations(sourceFiles(root));
  if (problems.length > 0) {
    console.error(`File length check failed (max ${MAX_LINES} lines per file):`);
    for (const problem of problems) console.error(`  ${problem}`);
    process.exit(1);
  }
  console.log(`File length check passed (max ${MAX_LINES} lines per file).`);
}
