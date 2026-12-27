// What the panel says, in English. `es.ts` has the same shape.

export const en = {
  product: 'tempro',
  loading: 'Loading…',
  retry: 'Try again',
  unreachable: 'The panel is not available',
  email: {
    title: 'Sign in',
    label: 'Email',
    hint: 'We will send you a code to sign in. There are no passwords.',
    send: 'Send code',
    sending: 'Sending…',
    missing: 'Enter your email address.',
  },
  code: {
    title: 'Enter the code',
    label: '6-digit code',
    sent: 'If {email} belongs to a member, a code is on its way.',
    hint: 'It lasts 10 minutes and only works in this tab: keep it open while you look at your email.',
    sign_in: 'Sign in',
    signing_in: 'Signing in…',
    send: 'Send another code',
    sending: 'Sending…',
    resent: 'You asked for another code. Only the newest one works.',
    change: 'Change email',
    incomplete: 'Enter the 6 digits of the code.',
  },
  notes: {
    ended: 'Your session ended. Sign in again.',
    signed_out: 'You signed out.',
    signed_out_everywhere: 'You signed out on every device.',
    everywhere_not_done:
      'Your session had already ended, so your other devices were not signed out. To do it, sign in and try again.',
    everywhere_unsure:
      'You are signed out here, but we could not confirm it for your other devices. To make sure, sign in and try again.',
  },
  /** Beside a session that is not the one that was on the page. */
  notices: {
    changed: 'This browser is now signed in as {email}.',
    left_alone: 'This browser is now signed in as {email}. We did not sign out that session.',
  },
  roles: { owner: 'Owner', admin: 'Admin', professional: 'Professional' },
  choose: {
    title: 'Choose a business',
    switch: 'Switch business',
  },
  home: {
    empty: 'You are signed in. The pages to manage the business are not available yet.',
  },
  none: {
    title: 'You have no business here',
    why: '{email} is not a member of any business now. Ask the owner to add you, or sign out and use another email.',
  },
  missing: {
    title: 'We cannot open this page',
    why: 'The address is wrong, or it belongs to a business you are not a member of.',
    back: 'Back to your business',
    back_many: 'Back to your businesses',
  },
  out: {
    here: 'Sign out',
    leaving: 'Signing out…',
    everywhere: 'Sign out everywhere',
    question: 'Sign out on every device?',
    consequence:
      'It ends your session on this and every other device. You will need a new code to sign in again.',
    cancel: 'Cancel',
  },
  /** After a request whose result nobody knows. */
  unsure: {
    code: 'The server did not confirm it. A code may have been sent, but it will not work here. Check your connection and ask for another one.',
    sign_in: 'We could not confirm that you signed in. Try the code again, or ask for another one.',
    sign_out: 'We could not confirm that you signed out. Try again.',
  },
  soon: 'in a moment',
  after: 'in {time}',
  errors: {
    too_many_codes: 'Too many codes were requested for this email. Ask for another one {when}.',
    rate_limited: 'Too many requests from your connection. Try again {when}.',
    invalid_sign_in_code:
      'That code does not work. Check it, or ask for another one: codes last 10 minutes, and only the newest works.',
    invalid_email: 'Check the email address.',
    sign_in_unavailable:
      'This server cannot send emails, so nobody can sign in. Contact whoever runs it.',
    temporarily_unavailable: 'The server is busy. Try again in a moment.',
    outcome_unknown: 'We do not know if it was done. Try again.',
    cross_site_request:
      'The server did not accept this page. Open the panel at its usual address and try again.',
    not_signed_in: 'You are not signed in.',
    internal_error: 'Something went wrong. Try again.',
    network: 'No connection with the server. Check your connection and try again.',
  },
};
