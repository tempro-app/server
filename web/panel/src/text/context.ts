import { createContext, use } from 'react';

import { type Language, TEXTS } from './index';

export const LanguageContext = createContext<Language>('en');

export function useText() {
  const language = use(LanguageContext);
  return { language, text: TEXTS[language] };
}
