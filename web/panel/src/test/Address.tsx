import { useLocation } from 'react-router';

/** Shows the address of the memory router to the tests. */
export function Address() {
  return <span data-testid="address">{useLocation().pathname}</span>;
}
