import type { ApiError } from '../api/client';
import { Page } from '../components/Page';
import { Title } from '../components/Title';
import { Button } from '../components/ui/button';
import { explain } from '../text';
import { useText } from '../text/context';

export function Loading() {
  const { text } = useText();
  return (
    <Page>
      <p role="status">{text.loading}</p>
    </Page>
  );
}

interface UnreachableProps {
  readonly error: ApiError;
  readonly onRetry: () => void;
}

/** The server did not say whether there is a session. */
export function Unreachable({ error, onRetry }: UnreachableProps) {
  const { language, text } = useText();
  return (
    <Page>
      <Title focus aria-describedby="why">
        {text.unreachable}
      </Title>
      <p id="why">{explain(error, language)}</p>
      <Button onClick={onRetry}>{text.retry}</Button>
    </Page>
  );
}
