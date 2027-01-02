import { describe, expect, it } from 'vitest';

import { ApiError, ERROR_CODES } from '../api/client';
import { en } from './en';
import { es } from './es';
import { chooseLanguage, explain, fill, TEXTS } from './index';

describe('chooseLanguage', () => {
  it.each([
    [['es-ES', 'en'], 'es'],
    [['es-419'], 'es'],
    [['en-GB', 'es'], 'en'],
    [['fr-FR', 'ES'], 'es'],
    [['fr', 'de'], 'en'],
    [['est'], 'en'],
    [[], 'en'],
  ])('%j is %s', (languages, expected) => {
    expect(chooseLanguage(languages)).toBe(expected);
  });
});

describe('fill', () => {
  it('puts the values as they are', () => {
    expect(fill('To {email}: {email}', { email: '$& {x}' })).toBe('To $& {x}: $& {x}');
  });
});

/** Every text with its path. */
function flat(texts: object, path = ''): [string, string][] {
  return Object.entries(texts).flatMap(([key, value]: [string, unknown]) =>
    typeof value === 'string' ? [[path + key, value]] : flat(value as object, `${path}${key}.`),
  );
}

describe('the languages', () => {
  it('have the same places to fill, and nothing empty', () => {
    const spanish = new Map(flat(es));
    const places = (text = '') => (text.match(/\{\w+\}/g) ?? []).sort();
    for (const [path, text] of flat(en)) {
      expect(text, path).not.toBe('');
      expect(spanish.get(path), path).toBeTruthy();
      expect(places(spanish.get(path)), path).toEqual(places(text));
    }
  });
});

describe('explain', () => {
  const wait = (seconds: number, language: 'en' | 'es' = 'en') =>
    explain(new ApiError('rate_limited', { wait: seconds }), language);

  it('says when to try again, never too early', () => {
    expect(wait(1)).toContain('in 1 second.');
    expect(wait(90)).toContain('in 90 seconds.');
    expect(wait(121)).toContain('in 3 minutes.');
    expect(wait(3600)).toContain('in 60 minutes.');
    expect(wait(7201)).toContain('in 3 hours.');
    expect(wait(121, 'es')).toContain('dentro de 3 minutos.');
    expect(wait(0)).toContain('in a moment.');
  });

  it('has a different message for every code, without places left', () => {
    for (const language of ['en', 'es'] as const) {
      const messages = ERROR_CODES.map((code) => explain(new ApiError(code), language));
      expect(new Set(messages).size).toBe(ERROR_CODES.length);
      for (const message of messages) expect(message).not.toMatch(/[{}]/);
    }
  });

  it('says that a code asked for in doubt does not work here', () => {
    for (const code of ['network', 'internal_error', 'outcome_unknown'] as const) {
      const error = new ApiError(code, { uncertain: true });
      expect(explain(error, 'en', 'code')).toBe(TEXTS.en.unsure.code);
    }
    expect(explain(new ApiError('network'), 'en', 'code')).toBe(TEXTS.en.errors.network);
  });

  it('says what is in doubt when the request can tell', () => {
    const error = new ApiError('outcome_unknown');
    expect(explain(error, 'en', 'sign_in')).toBe(TEXTS.en.unsure.sign_in);
    expect(explain(new ApiError('network'), 'en', 'sign_in')).toBe(TEXTS.en.errors.network);
  });
});
