import assert from 'node:assert/strict';
import { test } from 'node:test';

import { countLines, findViolations } from './file-length.mjs';

test('countLines handles empty text and a missing final newline', () => {
  assert.equal(countLines(''), 0);
  assert.equal(countLines('a\n'), 1);
  assert.equal(countLines('a\nb'), 2);
  assert.equal(countLines('a\nb\n'), 2);
});

test('a file at the limit passes and one over it fails', () => {
  assert.deepEqual(findViolations([{ path: 'a.rs', lines: 10 }], 10, {}), []);
  const problems = findViolations([{ path: 'a.rs', lines: 11 }], 10, {});
  assert.equal(problems.length, 1);
  assert.match(problems[0], /a\.rs: 11 lines \(limit 10\)/);
});

test('a frozen file may stay at or shrink below its recorded size', () => {
  const frozen = { 'big.rs': 20 };
  assert.deepEqual(findViolations([{ path: 'big.rs', lines: 20 }], 10, frozen), []);
  assert.deepEqual(findViolations([{ path: 'big.rs', lines: 15 }], 10, frozen), []);
});

test('a frozen file fails when it grows', () => {
  const problems = findViolations([{ path: 'big.rs', lines: 21 }], 10, { 'big.rs': 20 });
  assert.equal(problems.length, 1);
  assert.match(problems[0], /must not grow/);
});

test('a frozen file back within the limit must leave the list', () => {
  const problems = findViolations([{ path: 'big.rs', lines: 10 }], 10, { 'big.rs': 20 });
  assert.equal(problems.length, 1);
  assert.match(problems[0], /remove it from FROZEN/);
});

test('a frozen entry for a missing file fails', () => {
  const problems = findViolations([], 10, { 'gone.rs': 20 });
  assert.equal(problems.length, 1);
  assert.match(problems[0], /not found/);
});
