import './index.css';

import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { BrowserRouter } from 'react-router';

import { App } from './App';
import { chooseLanguage } from './text';
import { LanguageContext } from './text/context';

const container = document.getElementById('root');
if (!container) {
  throw new Error('Missing #root element');
}

const language = chooseLanguage(navigator.languages);
document.documentElement.lang = language;

createRoot(container).render(
  <StrictMode>
    <LanguageContext value={language}>
      <BrowserRouter basename={import.meta.env.BASE_URL}>
        <App />
      </BrowserRouter>
    </LanguageContext>
  </StrictMode>,
);
