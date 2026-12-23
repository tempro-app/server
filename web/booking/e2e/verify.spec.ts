// The Turnstile widget. Its script and the answers to the bookings are made
// up here, so the tests need no internet; the page, its policy and the
// openings are real.

import { type Page, expect, test } from '@playwright/test';

import { BOOKINGS, chooseService, chooseStaff, chooseTime, confirm, expectAccessible, fillDetails, next } from './customer.ts';
import { SITE_KEY, VERIFIED } from './servers.ts';

const SCRIPT = 'https://challenges.cloudflare.com/turnstile/v0/api.js*';

/** Gives a new token every time it is shown or reset. */
const WIDGET = `
  let options, tokens = 0;
  const pass = () => setTimeout(() => options.callback('token-' + ++tokens), 50);
  window.turnstile = {
    render(box, given) {
      options = window.given = given;
      box.textContent = 'widget';
      pass();
      return 'id';
    },
    reset: pass,
  };
`;

test.use({ baseURL: VERIFIED });

async function reachForm(page: Page, fill = true) {
  await page.goto('/b/demo');
  await chooseService(page);
  await chooseStaff(page, 'Anyone available');
  await chooseTime(page);
  await next(page);
  if (fill) await fillDetails(page, '+34 600 111 222');
}

const created = {
  manage_token: 'a'.repeat(64),
  booking: {
    id: '7f3c1e0a-5b52-4a3e-9d0f-2f6f0f1c9a11',
    status: 'confirmed',
    start: '2099-03-04T10:00:00+01:00',
    end: '2099-03-04T10:30:00+01:00',
    time_zone: 'Europe/Madrid',
    service: {
      id: '00000000-0000-4000-8000-00de00000201',
      name: 'Haircut',
      duration_minutes: 30,
      price: { amount_minor: 1500, currency: 'JPY' },
    },
    staff: { id: '00000000-0000-4000-8000-00de00000101', name: 'Marta' },
    customer: { name: 'Ana', phone: '+34600111222', email: null },
    manage_token_expires_at: '2099-03-11T10:30:00+01:00',
  },
};

test('every try has a token of its own', async ({ page }) => {
  await page.route(SCRIPT, (route) =>
    route.fulfill({ contentType: 'text/javascript', body: WIDGET }),
  );
  const tokens: unknown[] = [];
  await page.route(BOOKINGS, (route) => {
    tokens.push((route.request().postDataJSON() as { turnstile_token: unknown }).turnstile_token);
    return tokens.length === 1
      ? route.fulfill({
          status: 403,
          json: { error: { code: 'verification_failed', message: '' } },
        })
      : route.fulfill({ status: 201, json: created });
  });
  await reachForm(page);
  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('could not check that you are a person');
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  await expect(page.locator('#booking')).toContainText('¥1,500');
  expect(tokens).toEqual(['token-1', 'token-2']);
  const given = await page.evaluate(
    () => (window as unknown as { given: Record<string, unknown> }).given,
  );
  expect(given).toMatchObject({ sitekey: SITE_KEY, action: 'booking', language: 'en' });
});

test('where no emails are sent, no address is asked for nor sent, and the known one stays', async ({ page }) => {
  await page.route(SCRIPT, (route) =>
    route.fulfill({ contentType: 'text/javascript', body: WIDGET }),
  );
  const customers: unknown[] = [];
  await page.route(BOOKINGS, (route) => {
    customers.push((route.request().postDataJSON() as { customer: unknown }).customer);
    return route.fulfill({ status: 201, json: created });
  });
  // The device has one from a booking made when there were emails.
  await page.goto('/b/demo');
  await page.evaluate(() => {
    const customer = { name: 'Ana', phone: '+34600111222', email: 'ana@mail.example' };
    localStorage.setItem('tempro:demo', JSON.stringify({ bookings: [], customer }));
  });
  await reachForm(page, false);
  await expect(page.locator('#name')).toHaveValue('Ana');
  await expect(page.locator('#phone')).toHaveValue('+34600111222');
  await expect(page.locator('#email')).toBeHidden();
  await expect(page.locator('#email')).toHaveValue('');
  await expect(page.locator('form')).not.toContainText(/email|mail\.example/i);
  await expectAccessible(page);
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  expect(customers).toEqual([{ name: 'Ana', phone: '+34600111222', email: null }]);
  const kept = await page.evaluate(() => localStorage.getItem('tempro:demo'));
  expect(JSON.parse(kept ?? '')).toMatchObject({ customer: { email: 'ana@mail.example' } });

  // Forgotten is forgotten, also by the next booking.
  await page.getByRole('button', { name: 'Book another appointment' }).click();
  await page.getByRole('button', { name: 'Forget my details on this device' }).click();
  await reachForm(page);
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  const last = await page.evaluate(() => localStorage.getItem('tempro:demo'));
  expect(JSON.parse(last ?? '')).toMatchObject({ customer: { name: 'Ana María López', email: '' } });
});

test('a widget that does not load can be tried again', async ({ page }) => {
  let broken = true;
  await page.route(SCRIPT, (route) =>
    broken ? route.abort() : route.fulfill({ contentType: 'text/javascript', body: WIDGET }),
  );
  let sent = 0;
  await page.route(BOOKINGS, (route) => {
    sent += 1;
    return route.fulfill({ status: 201, json: created });
  });
  await reachForm(page);
  const note = page.locator('#widget-note');
  await expect(note).toContainText('did not work');
  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('could not check');
  expect(sent).toBe(0);
  broken = false;
  await expect(note).toContainText('did not work');
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(note).toBeHidden();
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  expect(sent).toBe(1);
});

test('a try that may have booked is repeated even without a token', async ({ page }) => {
  await page.route(SCRIPT, (route) =>
    route.fulfill({
      contentType: 'text/javascript',
      body: WIDGET.replace('reset: pass', "reset: () => options['error-callback']()"),
    }),
  );
  const sent: unknown[] = [];
  await page.route(BOOKINGS, (route) => {
    sent.push((route.request().postDataJSON() as { turnstile_token: unknown }).turnstile_token);
    // The server repeats its answer before it looks at the token.
    return sent.length === 1 ? route.abort() : route.fulfill({ status: 201, json: created });
  });
  await reachForm(page);
  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('No connection');
  await expect(page.locator('#widget-note')).toContainText('did not work');
  // Another one needs a token: it is not sent, and the doubt stays.
  await page.locator('#name').fill('Other');
  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('Ana María López, +34600111222');
  await page.getByRole('button', { name: 'Book this one anyway' }).click();
  await expect(page.getByRole('alert')).toContainText('could not check');
  await page.locator('#name').fill('Ana María López');
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  expect(sent).toEqual(['token-1', null]);
});

test('an error or an expired token of the widget is not the end', async ({ page }) => {
  await page.route(SCRIPT, (route) =>
    route.fulfill({ contentType: 'text/javascript', body: WIDGET }),
  );
  await reachForm(page);
  const note = page.locator('#widget-note');
  await expect(note).toBeHidden();
  const report = (event: string) =>
    page.evaluate((name) => {
      (window as unknown as { given: Record<string, () => void> }).given[name]?.();
    }, event);
  await report('expired-callback');
  await expect(note).toContainText('Checking');
  await report('error-callback');
  await expect(note).toContainText('did not work');
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(note).toBeHidden();
});

test('booking again without a reload has another token', async ({ page }) => {
  await page.route(SCRIPT, (route) =>
    route.fulfill({ contentType: 'text/javascript', body: WIDGET }),
  );
  const tokens: unknown[] = [];
  await page.route(BOOKINGS, (route) => {
    tokens.push((route.request().postDataJSON() as { turnstile_token: unknown }).turnstile_token);
    return route.fulfill({ status: 201, json: created });
  });
  await reachForm(page);
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  await page.locator('#again').click();
  await chooseService(page);
  await chooseStaff(page, 'Anyone available');
  await chooseTime(page);
  await next(page);
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  expect(tokens).toEqual(['token-1', 'token-2']);
});

test('a wait that ran out does not take the next token', async ({ page }) => {
  await page.clock.install();
  // Silent until it is reset.
  const body = WIDGET.replace("pass();\n      return 'id'", "return 'id'");
  await page.route(SCRIPT, (route) => route.fulfill({ contentType: 'text/javascript', body }));
  const tokens: unknown[] = [];
  await page.route(BOOKINGS, (route) => {
    tokens.push((route.request().postDataJSON() as { turnstile_token: unknown }).turnstile_token);
    return route.fulfill({ status: 201, json: created });
  });
  await reachForm(page);
  await confirm(page);
  await page.clock.fastForward(61_000);
  await expect(page.getByRole('alert')).toContainText('could not check');
  await page.clock.fastForward(1_000);
  await expect(page.locator('#widget-note')).toBeHidden();
  await confirm(page);
  await expect(page.getByRole('heading', { name: 'You are booked' })).toBeVisible();
  expect(tokens).toEqual(['token-1']);
});
