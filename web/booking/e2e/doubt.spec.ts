// What the page does when nobody knows if a request booked, when answers
// arrive late, and when the customer goes back meanwhile.

import { type Page, type Route, expect, test } from '@playwright/test';

import {
  AVAILABILITY,
  BOOKINGS,
  PAGE,
  book,
  chooseService,
  chooseStaff,
  clock,
  confirm,
  expectAccessible,
  fillDetails,
  next,
  reachDetails,
  times,
  title,
} from './customer.ts';

interface Sent {
  key: string | undefined;
  name: string;
  /** The booking made, if any. */
  id?: string;
}

/** Answers the requests to book in turn, and says what was sent. */
async function answer(page: Page, ...turns: ((route: Route, sent: Sent) => Promise<void>)[]) {
  const all: Sent[] = [];
  await page.route(BOOKINGS, async (route) => {
    const body = route.request().postDataJSON() as { customer: { name: string } };
    const sent = { key: route.request().headers()['idempotency-key'], name: body.customer.name };
    all.push(sent);
    await (turns[all.length - 1] ?? real)(route, sent);
  });
  return all;
}

async function real(route: Route, sent: Sent, lost = false) {
  const response = await route.fetch();
  const { booking } = (await response.json()) as { booking?: { id: string } };
  if (booking) sent.id = booking.id;
  await (lost ? route.abort() : route.fulfill({ response }));
}
const lost = (route: Route, sent: Sent) => real(route, sent, true);
const unsent = (route: Route) => route.abort();
const refuse = (status: number, code: string) => (route: Route) =>
  route.fulfill({ status, json: { error: { code, message: '' } } });

/** A turn that waits until it is told to go on. */
function held(then: (route: Route, sent: Sent) => Promise<void>) {
  let release = () => {};
  const go = new Promise<void>((resolve) => (release = resolve));
  const turn = async (route: Route, sent: Sent) => {
    await go;
    await then(route, sent);
  };
  return { turn, release: () => { release(); } };
}

const alert = (page: Page) => page.getByRole('alert');

/** A booking whose answer is lost, then other details. Returns its start. */
async function doubt(page: Page) {
  const start = await reachDetails(page, 'Quien esté disponible');
  await fillDetails(page);
  await page.locator('#email').fill('ana@mail.example');
  await confirm(page);
  await expect(alert(page)).toContainText('No hay conexión');
  return start;
}

test('a booking that may exist is checked before another is made', async ({ page }) => {
  const sent = await answer(page, lost);
  const start = await doubt(page);
  // Also after a reload, with everything chosen again.
  await reachDetails(page, 'Luis', 3);
  await fillDetails(page);
  await page.locator('#name').fill('Otra Persona');
  await confirm(page);
  await expect(alert(page)).toContainText('Puede que ya tengas');
  await expect(alert(page)).toContainText(clock(start));
  expect(sent).toHaveLength(1);

  await page.getByRole('button', { name: 'Confirmar esa cita' }).click();
  await expect(page.locator('#title-done')).toBeVisible();
  expect(sent).toHaveLength(2);
  expect(sent[1]).toEqual(sent[0]);
  await expect(page.locator('#booking')).toContainText(clock(start));
  await expect(page.locator('#booking')).toContainText('Ana María López');
});

test('the new booking can be made anyway, as it is by then', async ({ page }) => {
  const sent = await answer(page, unsent);
  await doubt(page);
  const phone = await page.locator('#phone').inputValue();
  await page.locator('#name').fill('Otra');
  await confirm(page);
  const anyway = page.getByRole('button', { name: 'Reservar esta de todos modos' });
  await expect(anyway).toBeVisible();
  // The details it was sent with, not those of the form.
  for (const detail of ['Ana María López', `+34${phone}`, 'ana@mail.example']) {
    await expect(alert(page)).toContainText(detail);
  }
  await expectAccessible(page);
  await page.locator('#name').fill('Otra Persona');
  await anyway.click();
  await expect(page.locator('#title-done')).toBeVisible();
  expect(sent.map(({ name }) => name)).toEqual(['Ana María López', 'Otra Persona']);
  expect(sent[1]?.key).not.toBe(sent[0]?.key);
});

test('a form with errors does not end the doubt', async ({ page }) => {
  const sent = await answer(page, unsent);
  await doubt(page);
  await page.locator('#name').fill('Otra');
  await confirm(page);
  await page.locator('#name').fill('');
  await page.getByRole('button', { name: 'Reservar esta de todos modos' }).click();
  await expect(page.locator('#name')).toBeFocused();
  await page.getByRole('button', { name: 'Confirmar esa cita' }).click();
  await expect(page.locator('#title-done')).toBeVisible();
  expect(sent).toHaveLength(2);
  expect(sent[1]?.key).toBe(sent[0]?.key);
});

test('a booking the server no longer knows by its key is never repeated', async ({ page }) => {
  await page.clock.install();
  const sent = await answer(page, unsent);
  await doubt(page);
  await page.locator('#name').fill('Otra');
  await confirm(page);
  const check = page.getByRole('button', { name: 'Confirmar esa cita' });
  await expect(check).toBeVisible();
  // It gets old with the question on the screen.
  await page.clock.fastForward('23:00:00');
  await check.click();
  await expect(alert(page)).toContainText('pregunta al negocio');
  await expect(check).toBeHidden();
  // The same content is no plain retry either.
  await page.locator('#name').fill('Ana María López');
  await confirm(page);
  await expect(alert(page)).toContainText('pregunta al negocio');
  await expect(check).toBeHidden();
  expect(sent).toHaveLength(1);
  await page.getByRole('button', { name: 'Reservar esta de todos modos' }).click();
  await expect(page.locator('#title-done')).toBeVisible();
  expect(sent).toHaveLength(2);
  expect(sent[1]?.key).not.toBe(sent[0]?.key);
});

test('nothing can be forgotten while a booking is being sent', async ({ page }) => {
  const { turn, release } = held(refuse(409, 'too_many_active_bookings'));
  await answer(page, unsent, turn);
  await doubt(page);
  const forget = page.locator('#forget');
  await expect(forget).toBeVisible();
  await confirm(page);
  await expect(forget).toBeHidden();
  for (let i = 0; i < 3; i += 1) await page.goBack();
  await expect(title(page)).toHaveText('Elige un servicio');
  await expect(forget).toBeHidden();
  release();
  await expect(alert(page)).toContainText('máximo');
  await expect(alert(page)).toBeFocused();
  await expect(forget).toBeVisible();
});

test('only a definite refusal ends the doubt', async ({ page }) => {
  const sent = await answer(
    page,
    unsent,
    refuse(429, 'rate_limited'),
    refuse(503, 'temporarily_unavailable'),
    refuse(409, 'too_many_active_bookings'),
  );
  await doubt(page);
  for (const text of ['Demasiadas', 'ocupado']) {
    await confirm(page);
    await expect(alert(page)).toContainText(text);
  }
  await page.locator('#name').fill('Otra Persona');
  await confirm(page);
  await expect(alert(page)).toContainText('Puede que ya tengas');
  expect(sent).toHaveLength(3);
  // The check says that there is no such booking.
  await page.getByRole('button', { name: 'Confirmar esa cita' }).click();
  await expect(alert(page)).toContainText('no se hizo');
  expect(new Set(sent.map(({ key }) => key)).size).toBe(1);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
  expect(sent[4]?.name).toBe('Otra Persona');
});

test('a late check does not remember what was forgotten', async ({ page }) => {
  await book(page);
  let release = () => {};
  const go = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/v1/businesses/demo/booking', async (route) => {
    await go;
    await route.continue();
  });
  const answered = page.waitForResponse('**/v1/businesses/demo/booking');
  await page.goto(PAGE);
  await page.locator('#forget').click();
  release();
  await (await answered).finished();
  await page.waitForTimeout(200);
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
  await expect(page.locator('#upcoming')).toBeHidden();
});

test('what was forgotten does not come back with the history', async ({ page }) => {
  const { phone } = await book(page);
  await page.locator('#again').click();
  await page.locator('#forget').click();
  await page.goBack();
  await expect(title(page)).toHaveText('Elige un servicio');
  const html = await page.content();
  expect(html).not.toContain(phone);
  expect(html).not.toMatch(/#[0-9a-f]{64}/);
});

test('details of a failed try can be forgotten', async ({ page }) => {
  await answer(page, unsent);
  await doubt(page);
  await page.locator('#forget').click();
  expect(await page.evaluate(() => sessionStorage.length + localStorage.length)).toBe(0);
  await expect(page.locator('#forget')).toBeHidden();
});

test('a time chosen with another professional waits for the openings', async ({ page }) => {
  await reachDetails(page);
  await fillDetails(page);
  await page.goBack();
  await page.goBack();
  let release = () => {};
  const go = new Promise<void>((resolve) => (release = resolve));
  await page.route(AVAILABILITY, async (route) => {
    await go;
    const response = await route.fetch();
    const { days } = (await response.json()) as { days: { starts: string[] }[] };
    // Luis has nothing at that time.
    await route.fulfill({ json: { days: days.map((day) => ({ ...day, starts: day.starts.slice(-1) })) } });
  });
  await chooseStaff(page, 'Luis');
  await expect(page.locator('#picker')).toHaveAttribute('aria-busy', 'true');
  await expect(page.locator('#next')).toBeHidden();
  release();
  await expect(times(page)).toHaveCount(1);
  await expect(page.locator('#next')).toBeHidden();
  await times(page).check();
  await next(page);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
});

test('later dates work without the first ones', async ({ page }) => {
  await page.goto(PAGE);
  await page.route(AVAILABILITY, (route) => route.abort(), { times: 1 });
  await chooseService(page);
  await chooseStaff(page, 'Marta');
  await expect(page.locator('#picker-retry')).toBeVisible();
  await page.locator('#later').click();
  await times(page).first().check();
  await next(page);
  await expect(page.locator('#name')).toBeVisible();
});

test('openings that arrive after the time step leave the choice alone', async ({ page }) => {
  await page.clock.install();
  await reachDetails(page);
  await fillDetails(page);
  await page.goBack();
  await expect(times(page).first()).toBeVisible();
  let release = () => {};
  const go = new Promise<void>((resolve) => (release = resolve));
  await page.route(AVAILABILITY, async (route) => {
    await go;
    await route.fulfill({ json: { days: [] } }).catch(() => null);
  });
  // Away and back: the openings are asked for again.
  for (const hidden of [true, false]) {
    await page.evaluate((value) => {
      Object.defineProperty(document, 'hidden', { configurable: true, value });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
    if (hidden) await page.clock.fastForward('02:00');
  }
  await expect(page.locator('#next')).toBeHidden();
  await page.goForward();
  release();
  await page.waitForTimeout(200);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeVisible();
});

for (const [code, text] of [
  ['outside_booking_window', 'ya no se puede reservar'],
  ['slot_unavailable', 'Alguien acaba de reservar'],
  ['invalid_phone', 'Revisa el teléfono'],
] as const) {
  test(`going back while sending keeps the page and the message: ${code}`, async ({ page }) => {
    for (const steps of [1, 2, 3]) {
      const { turn, release } = held(refuse(422, code));
      await answer(page, turn);
      await reachDetails(page);
      await fillDetails(page);
      await confirm(page);
      for (let i = 0; i < steps; i += 1) await page.goBack();
      const expected = ['', 'Elige día y hora', '¿Con quién?', 'Elige un servicio'][steps] ?? '';
      await expect(title(page)).toHaveText(expected);
      release();
      await expect(alert(page)).toContainText(text);
      await expect(title(page)).toHaveText(expected);
      expect(page.url()).toContain(PAGE);
      if (steps === 1) await expect(times(page).first()).toBeVisible();
      await page.unroute(BOOKINGS);
      await page.evaluate(() => { sessionStorage.clear(); });
    }
  });
}
