import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { App } from './App';

describe('App', () => {
  it('renders the product name and today summary', () => {
    render(<App />);
    expect(screen.getByRole('heading', { level: 1, name: 'tempro' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Appointment summary' })).toBeInTheDocument();
  });
});
