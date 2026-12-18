import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { AppointmentSummary } from './AppointmentSummary';

describe('AppointmentSummary', () => {
  it('shows an empty state when there are no appointments', () => {
    render(<AppointmentSummary date="Monday, 2 March" count={0} />);
    expect(screen.getByRole('heading', { name: 'Monday, 2 March' })).toBeInTheDocument();
    expect(screen.getByText('No appointments')).toBeInTheDocument();
  });

  it('uses the singular for exactly one appointment', () => {
    render(<AppointmentSummary date="Today" count={1} />);
    expect(screen.getByText('1 appointment')).toBeInTheDocument();
  });

  it('uses the plural for several appointments', () => {
    render(<AppointmentSummary date="Today" count={7} />);
    expect(screen.getByText('7 appointments')).toBeInTheDocument();
  });

  it('rejects negative or fractional counts', () => {
    expect(() => render(<AppointmentSummary date="Today" count={-1} />)).toThrow(RangeError);
    expect(() => render(<AppointmentSummary date="Today" count={1.5} />)).toThrow(RangeError);
  });
});
