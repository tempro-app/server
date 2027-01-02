// Opens the panel at an address, as `main.tsx` does.

import { render, screen } from '@testing-library/react';
import { userEvent } from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';

import { App } from '../App';
import type { Language } from '../text';
import { LanguageContext } from '../text/context';
import { Address } from './Address';

export function open(path = '/', language: Language = 'en') {
  render(
    <LanguageContext value={language}>
      <MemoryRouter initialEntries={[path]}>
        <App />
        <Address />
      </MemoryRouter>
    </LanguageContext>,
  );
  return userEvent.setup();
}

export const address = () => screen.getByTestId('address').textContent;
export const button = (name: string) => screen.getByRole('button', { name });
export const heading = (name: string) => screen.findByRole('heading', { level: 1, name });
