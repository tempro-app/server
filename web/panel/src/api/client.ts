// Requests to the panel API (`api/openapi.yaml`). The session is in cookies
// that no script can read: only the answers say whether there is one.

const TIMEOUT_MS = 20_000;

/** The codes of the contract that a screen can meet, and `network`. */
export const ERROR_CODES = [
  'too_many_codes',
  'rate_limited',
  'invalid_sign_in_code',
  'invalid_email',
  'sign_in_unavailable',
  'temporarily_unavailable',
  'outcome_unknown',
  'cross_site_request',
  'not_signed_in',
  'internal_error',
  'network',
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number];

/** A refused or lost request. */
export class ApiError extends Error {
  readonly code: ErrorCode;
  /** Seconds until trying again can help; 0 when nobody said. */
  readonly wait: number;
  /** Whether the server may have done it all the same. */
  readonly uncertain: boolean;

  constructor(code: ErrorCode, { wait = 0, uncertain = false } = {}) {
    super(code);
    this.code = code;
    this.wait = wait;
    this.uncertain = uncertain;
  }
}

export const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null;

function refusal(response: Response, answer: unknown) {
  const said = isObject(answer) && isObject(answer.error) ? answer.error.code : null;
  // The rest get one message: codes that only a mistake in this page can cause,
  // such as `malformed_json` or `unsupported_media_type`, and what a proxy says.
  const code = ERROR_CODES.find((known) => known === said) ?? 'internal_error';
  return new ApiError(code, {
    wait: Number(response.headers.get('Retry-After')) || 0,
    // The server is sure about its 503; a proxy never says one of its codes.
    uncertain: response.status >= 500 && (response.status !== 503 || code === 'internal_error'),
  });
}

/**
 * Sends `body` as JSON, or only reads without one. `parse` returns `null` for
 * an answer that is not the expected one, such as the page of a proxy.
 */
export async function call<T>(
  path: string,
  parse: (answer: unknown) => T | null,
  body?: object,
): Promise<T> {
  let response: Response;
  let text: string;
  try {
    response = await fetch(`/v1/panel/${path}`, {
      cache: 'no-store',
      credentials: 'same-origin',
      signal: AbortSignal.timeout(TIMEOUT_MS),
      ...(body && {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      }),
    });
    text = await response.text();
  } catch {
    throw new ApiError('network', { uncertain: true });
  }
  let answer: unknown = null;
  try {
    answer = JSON.parse(text);
  } catch {
    // Not the server: decided below.
  }
  if (!response.ok) throw refusal(response, answer);
  const parsed = parse(answer);
  if (parsed === null) throw new ApiError('internal_error', { uncertain: true });
  return parsed;
}
