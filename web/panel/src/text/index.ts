import type { ApiError } from '../api/client';
import { en } from './en';
import { es } from './es';

export type Text = typeof en;
export type Language = 'en' | 'es';

export const TEXTS: Record<Language, Text> = { en, es };

/** The first language of the browser that the panel speaks. */
export function chooseLanguage(languages: readonly string[]): Language {
  for (const language of languages) {
    const [primary = ''] = language.toLowerCase().split('-');
    if (primary === 'en' || primary === 'es') return primary;
  }
  return 'en';
}

/** Puts each value in its `{place}`. */
export const fill = (text: string, values: Record<string, string>) =>
  text.replace(/\{(\w+)\}/g, (place, name: string) => values[name] ?? place);

const MINUTE = 60;
const HOUR = 60 * MINUTE;

function duration(seconds: number, language: Language) {
  const [amount, unit] =
    seconds > 2 * HOUR
      ? [seconds / HOUR, 'hour']
      : seconds > 2 * MINUTE
        ? [seconds / MINUTE, 'minute']
        : [seconds, 'second'];
  const format = new Intl.NumberFormat(language, { style: 'unit', unit, unitDisplay: 'long' });
  // Up: trying before the time is refused again.
  return format.format(Math.ceil(amount));
}

/** What to say about a failure. `about` is what was asked for. */
export function explain(error: ApiError, language: Language, about?: keyof Text['unsure']) {
  const text = TEXTS[language];
  if (error.code === 'outcome_unknown' && about) return text.unsure[about];
  // However the answer was lost, the challenge was in it.
  if (error.uncertain && about === 'code') return text.unsure.code;
  const when = error.wait
    ? fill(text.after, { time: duration(error.wait, language) })
    : text.soon;
  return fill(text.errors[error.code], { when });
}
