import { gzipSync } from 'node:zlib';

import { expect, test } from '@playwright/test';

import {
  AVAILABILITY,
  BOOKINGS,
  PAGE,
  book,
  chooseService,
  chooseStaff,
  chooseTime,
  clock,
  confirm,
  expectNoSidewaysScroll,
  fillDetails,
  next,
  reachDetails,
  times,
  title,
} from './customer.ts';

// Anything the browser complains about: a blocked script, an uncaught error.
const complaints: string[] = [];
test.beforeEach(({ page }) => {
  complaints.length = 0;
  page.on('pageerror', (error) => complaints.push(String(error)));
  page.on('console', (message) => {
    const text = message.text();
    // The browser logs every answer that is not a success.
    if (message.type() === 'error' && !text.startsWith('Failed to load resource')) {
      complaints.push(text);
    }
  });
});
test.afterEach(() => {
  expect(complaints).toEqual([]);
});

test('a guest books with a name and a phone', async ({ page }) => {
  const { start, phone } = await book(page, 'Quien esté disponible');
  await expect(title(page)).toHaveText('Cita confirmada');
  const facts = page.locator('#booking');
  await expect(facts).toContainText(clock(start));
  await expect(facts).toContainText('Haircut, 30 min');
  await expect(facts).toContainText(/Marta|Luis/);
  await expect(facts).toContainText('15,00');
  await expect(facts).toContainText(`+34${phone}`);

  const download = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Añadir al calendario' }).click();
  expect((await download).suggestedFilename()).toBe('demo.ics');
});

test('a page opened from the printed code books like any other', async ({ page }) => {
  await page.goto(`${PAGE}?src=qr`);
  await chooseService(page);
  await chooseStaff(page, 'Marta');
  const start = await chooseTime(page);
  await next(page);
  await fillDetails(page);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeFocused();
  await page.locator('#view').click();
  await expect(page).toHaveURL(/\/b\/demo\/booking#[0-9a-f]{64}$/);
  await expect(page.locator('#booking')).toContainText(clock(start));
});

test('the booking and the details are remembered until they are forgotten', async ({ page }) => {
  const start = await reachDetails(page);
  const phone = await fillDetails(page);
  await page.locator('#email').fill('ana@mail.example');
  await confirm(page);
  await expect(page.locator('#title-done')).toBeFocused();
  await page.reload();
  const upcoming = page.getByRole('region', { name: 'Tu próxima cita' });
  await expect(upcoming).toContainText(clock(start));
  await expect(upcoming.getByRole('link', { name: 'Cancelar' })).toBeVisible();

  await reachDetails(page, 'Luis');
  await expect(page.locator('#name')).toHaveValue('Ana María López');
  await expect(page.locator('#phone')).toHaveValue(`+34${phone}`);
  await expect(page.locator('#email')).toHaveValue('ana@mail.example');
  await page.getByRole('button', { name: 'Olvidar mis datos' }).click();
  await expect(page.locator('#name')).toHaveValue('');
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
  await page.goto(PAGE);
  await expect(upcoming).toBeHidden();
});

test('an address that is cleared is not remembered', async ({ page }) => {
  const remembered = () =>
    page.evaluate(() => {
      const memory = JSON.parse(localStorage.getItem('tempro:demo') ?? '{}') as {
        customer?: { email: string };
      };
      return memory.customer?.email;
    });
  await reachDetails(page);
  await fillDetails(page);
  await page.locator('#email').fill('ana@mail.example');
  await confirm(page);
  await expect(page.locator('#title-done')).toBeFocused();
  expect(await remembered()).toBe('ana@mail.example');
  await reachDetails(page, 'Luis');
  await expect(page.locator('#email')).toHaveValue('ana@mail.example');
  await page.locator('#email').fill('');
  await confirm(page);
  await expect(page.locator('#title-done')).toBeFocused();
  expect(await remembered()).toBe('');
});

test('a time somebody else took is replaced without typing again', async ({ page, browser }) => {
  const start = await reachDetails(page);
  const phone = await fillDetails(page);

  const other = await browser.newContext();
  const taken = await book(await other.newPage());
  expect(taken.start).toBe(start);
  await other.close();

  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('Alguien acaba de reservar esa hora');
  await expect(title(page)).toHaveText('Elige día y hora');
  await expect(page.locator(`#times input[value="${start}"]`)).toHaveCount(0);
  await expect(page.locator('#next')).toBeHidden();
  await times(page).first().check();
  await next(page);
  await expect(page.locator('#phone')).toHaveValue(phone);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
});

test('a request that never arrived is repeated with its key', async ({ page }) => {
  await reachDetails(page);
  await fillDetails(page);
  const keys: (string | undefined)[] = [];
  await page.route(BOOKINGS, async (route) => {
    keys.push(route.request().headers()['idempotency-key']);
    if (keys.length === 1) await route.abort('connectionfailed');
    else await route.continue();
  });
  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('No hay conexión');
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
  await expect(page.locator('#share')).toBeVisible();
  expect(keys).toHaveLength(2);
  expect(keys[0]).toMatch(/^[0-9a-f-]{36}$/);
  expect(keys[1]).toBe(keys[0]);
});

test('a lost answer never books twice', async ({ page }) => {
  await reachDetails(page, 'Quien esté disponible');
  await fillDetails(page);
  const ids: string[] = [];
  const read = (json: unknown) => (json as { booking: { id: string } }).booking.id;
  await page.route(BOOKINGS, async (route) => {
    const response = await route.fetch();
    ids.push(read(await response.json()));
    if (ids.length === 1) await route.abort('connectionreset');
    else await route.fulfill({ response });
  });
  await confirm(page);
  await expect(page.getByRole('alert')).toContainText('No hay conexión');
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
  expect(ids).toHaveLength(2);
  expect(ids[1]).toBe(ids[0]);
  // The secret was in the answer that got lost.
  await expect(page.locator('#no-link')).toBeVisible();
  await expect(page.locator('#share')).toBeHidden();
  await expect(page.locator('#view')).toBeHidden();
});

test('a double tap sends one request', async ({ page }) => {
  await reachDetails(page);
  await fillDetails(page);
  let sent = 0;
  await page.route(BOOKINGS, async (route) => {
    sent += 1;
    await new Promise((resolve) => setTimeout(resolve, 300));
    await route.continue();
  });
  await page.locator('#confirm').dblclick();
  await page.locator('#phone').press('Enter');
  await expect(page.locator('#title-done')).toBeVisible();
  expect(sent).toBe(1);
});

test('back goes one step back and keeps the choices', async ({ page }) => {
  const start = await reachDetails(page);
  await fillDetails(page, '600 111 222');
  await page.goBack();
  await expect(title(page)).toHaveText('Elige día y hora');
  await expect(page.locator(`#times input[value="${start}"]`)).toBeChecked();
  await page.goForward();
  await expect(page.locator('#phone')).toHaveValue('600 111 222');
  await page.goBack();
  await page.getByRole('button', { name: 'Atrás' }).click();
  await expect(title(page)).toHaveText('¿Con quién?');
  await page.goBack();
  await expect(title(page)).toHaveText('Elige un servicio');
});

test('what is wrong is said next to its field, and the first one has the focus', async ({ page }) => {
  await reachDetails(page);
  let sent = 0;
  page.on('request', (request) => (sent += Number(request.method() === 'POST')));
  await confirm(page);
  const [name, phone, email] = ['#name', '#phone', '#email'].map((id) => page.locator(id));
  if (!name || !phone || !email) throw new Error('fields');
  await expect(name).toBeFocused();
  await expect(name).toHaveAccessibleDescription('Escribe tu nombre.');
  await name.fill('Ana');
  await expect(page.locator('#name-error')).toBeHidden();
  await phone.fill('12');
  await email.fill('ana@');
  await confirm(page);
  await expect(phone).toBeFocused();
  await expect(phone).toHaveAttribute('aria-invalid', 'true');
  await expect(phone).toHaveAccessibleDescription(/Escribe un teléfono completo/);
  await expect(page.locator('#email-error')).toBeVisible();
  await phone.fill('0044 7700 900123');
  await expect(page.locator('#phone-hint')).toContainText('+447700900123');
  await phone.fill('600 111 222');
  await expect(page.locator('#phone-hint')).toContainText('+34600111222');
  expect(sent).toBe(0);
});

test('the errors of the server have a text and a way out', async ({ page }) => {
  await reachDetails(page);
  await fillDetails(page);
  let answer = { status: 500, code: '', headers: {} };
  await page.route(BOOKINGS, (route) =>
    route.fulfill({
      status: answer.status,
      headers: answer.headers,
      json: { error: { code: answer.code, message: 'for developers' } },
    }),
  );
  const alert = page.getByRole('alert');
  for (const [status, code, text] of [
    [409, 'too_many_active_bookings', 'máximo de citas'],
    [500, 'outcome_unknown', 'No sabemos si'],
    [503, 'temporarily_unavailable', 'ocupado'],
    [500, 'something_new', 'Algo ha fallado'],
  ] as const) {
    answer = { status, code, headers: {} };
    await confirm(page);
    await expect(alert).toContainText(text);
    await expect(alert).toBeFocused();
    await expect(alert).not.toContainText('developers');
  }
  answer = { status: 422, code: 'invalid_phone', headers: {} };
  await confirm(page);
  await expect(page.locator('#phone')).toBeFocused();
  await expect(page.locator('#phone-error')).toBeVisible();

  answer = { status: 429, code: 'rate_limited', headers: { 'Retry-After': '2' } };
  await page.locator('#phone').fill('600111222');
  await confirm(page);
  await expect(alert).toContainText('2 segundos');
  await expect(page.locator('#confirm')).toHaveAttribute('aria-disabled', 'true');
  await expect(page.locator('#confirm')).toHaveAttribute('aria-disabled', 'false');

  answer = { status: 404, code: 'service_not_found', headers: {} };
  await confirm(page);
  await expect(alert.getByRole('button', { name: 'Recargar la página' })).toBeVisible();

  answer = { status: 422, code: 'outside_booking_window', headers: {} };
  await confirm(page);
  await expect(title(page)).toHaveText('Elige día y hora');
  await expect(alert).toContainText('ya no se puede reservar');
});

test('openings are asked for once, and again after being away', async ({ page }) => {
  let asked = 0;
  page.on('request', (request) => (asked += Number(request.url().includes('/availability'))));
  await page.clock.install();
  await page.goto(PAGE);
  await chooseService(page);
  expect(asked).toBe(0);
  await chooseStaff(page, 'Marta');
  const start = await chooseTime(page);
  await page.locator('#earlier').click();
  await page.goBack();
  await chooseStaff(page, 'Marta');
  await expect(times(page).first()).toBeVisible();
  expect(asked).toBe(1);

  await chooseTime(page);
  const show = (hidden: boolean) =>
    page.evaluate((value) => {
      Object.defineProperty(document, 'hidden', { configurable: true, value });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  await show(true);
  await show(false);
  expect(asked).toBe(1);
  await show(true);
  await page.clock.fastForward('02:00');
  await show(false);
  await expect.poll(() => asked).toBe(2);
  await expect(page.locator(`#times input[value="${start}"]`)).toBeChecked();
});

const empty = (url: string) => {
  const query = new URL(url).searchParams;
  const first = Date.parse(`${query.get('from') ?? ''}T12:00:00Z`);
  return Array.from({ length: Number(query.get('days')) }, (_, i) => ({
    date: new Date(first + i * 86_400_000).toISOString().slice(0, 10),
    starts: [] as string[],
  }));
};

test('the first openings may be weeks away, or nowhere', async ({ page }) => {
  let batches = 0;
  let open = true;
  await page.route(AVAILABILITY, async (route) => {
    const days = empty(route.request().url());
    batches += 1;
    const day = days[10];
    if (open && batches === 2 && day) day.starts = [`${day.date}T10:30:00+01:00`];
    await route.fulfill({ json: { days } });
  });
  await page.goto(PAGE);
  await chooseService(page);
  await chooseStaff(page, 'Marta');
  await expect(times(page)).toHaveCount(1);
  await expect(page.locator('#days input:disabled')).toHaveCount(6);
  await expect(page.locator('#earlier')).toHaveAttribute('aria-disabled', 'true');
  await page.locator('#later').click();
  await expect(page.locator('#picker-note')).toHaveText('No hay huecos más adelante.');
  await expect(page.locator('#later')).toHaveAttribute('aria-disabled', 'true');

  open = false;
  await page.goBack();
  await chooseStaff(page, 'Luis');
  await expect(page.locator('#picker-note')).toContainText('No hay huecos en las próximas semanas');
  await expect(page.locator('#days')).toBeHidden();
});

test('a slow answer does not replace a newer one', async ({ page }) => {
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route(AVAILABILITY, async (route) => {
    if (!route.request().url().includes('staff_id')) await held;
    await route.continue().catch(() => null);
  });
  await page.goto(PAGE);
  await chooseService(page);
  await chooseStaff(page, 'Quien esté disponible');
  await page.goBack();
  await chooseStaff(page, 'Luis');
  await expect(times(page).first()).toBeVisible();
  const before = await page.locator('#times').textContent();
  release();
  await page.waitForTimeout(300);
  expect(await page.locator('#times').textContent()).toBe(before);
  await expect(page.locator('#picker')).toHaveAttribute('aria-busy', 'false');
});

test('openings that cannot be loaded can be asked for again', async ({ page }) => {
  await page.route(AVAILABILITY, (route) => route.abort(), { times: 1 });
  await page.goto(PAGE);
  await chooseService(page);
  await chooseStaff(page, 'Marta');
  await expect(page.locator('#picker-note')).toContainText('No hay conexión');
  await page.getByRole('button', { name: 'Volver a intentarlo' }).click();
  await expect(times(page).first()).toBeVisible();
  await expect(page.locator('#picker-note')).toBeHidden();
});

test('a service only one professional performs skips the choice', async ({ page }) => {
  await page.goto(PAGE);
  await chooseService(page, 'Haircut and beard');
  await expect(title(page)).toHaveText('Elige día y hora');
  await expect(page.locator('#chosen-what')).toContainText('Marta');
});

test('nothing scrolls sideways on a narrow phone', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto(PAGE);
  await expectNoSidewaysScroll(page);
  await chooseService(page);
  await expectNoSidewaysScroll(page);
  await chooseStaff(page, 'Luis');
  await chooseTime(page);
  await expectNoSidewaysScroll(page);
  const day = await page.locator('.day').first().boundingBox();
  expect(day?.width).toBeGreaterThanOrEqual(44);
  await next(page);
  await expectNoSidewaysScroll(page);
  await fillDetails(page);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
  await expectNoSidewaysScroll(page);
  await page.locator('#view').click();
  await expect(page.locator('#title-view')).toBeVisible();
  await expectNoSidewaysScroll(page);
});

test('it works where nothing can be stored', async ({ page }) => {
  await page.addInitScript(() => {
    for (const name of ['localStorage', 'sessionStorage']) {
      Object.defineProperty(window, name, {
        get() {
          throw new DOMException('denied', 'SecurityError');
        },
      });
    }
  });
  await book(page);
  await expect(page.locator('#view')).toBeVisible();
});

test.describe('on a device in another time zone', () => {
  test.use({ timezoneId: 'America/New_York' });

  test('times are those of the business, and it says so', async ({ page }) => {
    const start = await reachDetails(page);
    await expect(page.locator('#chosen-when')).toContainText(clock(start));
    await page.goBack();
    const chosen = page.locator('#times label', { has: page.locator('input:checked') });
    await expect(chosen).toHaveText(clock(start));
    await expect(page.locator('#zone')).toContainText('Europe/Madrid');
  });
});

test('at home the time zone is not mentioned', async ({ page }) => {
  await page.goto(PAGE);
  await chooseService(page);
  await chooseStaff(page, 'Marta');
  await expect(times(page).first()).toBeVisible();
  await expect(page.locator('#zone')).toBeHidden();
});

test('an unknown business has a page in the language of the visitor', async ({ page }) => {
  const response = await page.goto('/b/nobody');
  expect(response?.status()).toBe(404);
  await expect(page.getByRole('heading')).toHaveText('Página no encontrada');
});

test.describe('without JavaScript', () => {
  test.use({ javaScriptEnabled: false });

  test('the services are listed and the page says what is missing', async ({ page }) => {
    await page.goto(PAGE);
    // Playwright does not search <noscript> by its text.
    const note = page.locator('noscript .alert');
    await expect(note).toBeVisible();
    await expect(note).toContainText('hace falta JavaScript');
    await expect(page.getByText('Haircut and beard')).toBeVisible();
    await expect(page.getByText('Con Marta, Luis')).toBeVisible();
  });
});

test('the scripts stay small', async ({ page, request }) => {
  const files = new Map<string, Buffer>();
  for (const path of [PAGE, `${PAGE}/booking`]) {
    const html = await (await page.goto(path))?.text();
    for (const [url] of html?.matchAll(/\/assets\/\w+\.js\?v=\w+/g) ?? []) {
      files.set(url, await (await request.get(url)).body());
    }
  }
  expect(files.size).toBe(10);
  const total = (size: (file: Buffer) => number) =>
    [...files.values()].reduce((sum, file) => sum + size(file), 0);
  const raw = total((file) => file.length);
  const compressed = total((file) => gzipSync(file).length);
  console.log('scripts:', raw, 'bytes,', compressed, 'with gzip');
  expect(compressed).toBeLessThanOrEqual(15 * 1024);
});
