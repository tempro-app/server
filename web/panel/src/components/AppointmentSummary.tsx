export interface AppointmentSummaryProps {
  /** Already formatted, human readable date label (e.g. "Today"). */
  readonly date: string;
  /** Number of appointments booked for that date. */
  readonly count: number;
}

function describeCount(count: number): string {
  if (!Number.isInteger(count) || count < 0) {
    throw new RangeError(`count must be a non-negative integer, got ${String(count)}`);
  }
  if (count === 0) return 'No appointments';
  return count === 1 ? '1 appointment' : `${String(count)} appointments`;
}

/** Presentational summary of how many appointments a day has. */
export function AppointmentSummary({ date, count }: AppointmentSummaryProps) {
  return (
    <section aria-label="Appointment summary">
      <h2>{date}</h2>
      <p>{describeCount(count)}</p>
    </section>
  );
}
