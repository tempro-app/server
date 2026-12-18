import { AppointmentSummary } from './components/AppointmentSummary';

export function App() {
  return (
    <main>
      <h1>tempro</h1>
      <AppointmentSummary date="Today" count={0} />
    </main>
  );
}
