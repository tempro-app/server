import { type Page, expect, test } from '@playwright/test';

import {
  PAGE,
  book,
  chooseTime,
  clock,
  expectNoSidewaysScroll,
  next,
  times,
  title,
} from './customer.ts';

const MANAGE = `${PAGE}/booking`;
const VIEW = '**/v1/businesses/demo/booking';

/** Books and returns the private link and the start. */
async function booked(page: Page, index = 0) {
  const { start } = await book(page, 'Marta', index);
  const link = await page.locator('#view').getAttribute('href');
  if (!link) throw new Error('no link');
  return { link, start };
}

test('a booking is moved from another device', async ({ page, browser }) => {
  const { link, start } = await booked(page);
  const context = await browser.newContext();
  const other = await context.newPage();
  const sent: string[] = [];
  other.on('request', (request) => sent.push(request.url()));
  await other.goto(link);
  await expect(title(other)).toHaveText('Tu cita está confirmada');
  await expect(other.locator('#booking')).toContainText(clock(start));

  await other.getByRole('button', { name: 'Cambiar día u hora' }).click();
  const moved = await chooseTime(other, 3);
  expect(moved).not.toBe(start);
  await next(other);
  await expect(title(other)).toBeFocused();
  await expect(other.locator('#booking')).toContainText(clock(moved));
  await expect(other.getByRole('status')).toHaveText('Tu cita se ha cambiado.');

  // The secret never was in an address the server sees.
  const secret = link.split('#')[1] ?? '';
  expect(secret).toMatch(/^[0-9a-f]{64}$/);
  expect(sent.filter((url) => url.includes(secret) && !url.includes('#'))).toEqual([]);

  // Both devices know the new time.
  for (const device of [other, page]) {
    await device.goto(PAGE);
    await expect(device.locator('#upcoming')).toContainText(clock(moved));
  }
  await context.close();
});

test('a booking is cancelled from the page that remembers it', async ({ page }) => {
  const { link } = await booked(page);
  await page.goto(PAGE);
  await page.locator('#upcoming').getByRole('link', { name: 'Cancelar' }).click();
  await expect(title(page)).toHaveText('¿Cancelar esta cita?');
  await page.getByRole('button', { name: 'No, mantenerla' }).click();
  await expect(title(page)).toHaveText('Tu cita está confirmada');
  await page.getByRole('button', { name: 'Cancelar cita' }).click();
  await page.getByRole('button', { name: 'Sí, cancelar' }).dblclick();
  await expect(title(page)).toHaveText('Tu cita está cancelada');
  await expect(page.locator('#move')).toBeHidden();
  await expect(page.locator('#cancel')).toBeHidden();
  await page.goto(PAGE);
  await expect(page.locator('#title-service')).toBeVisible();
  await expect(page.locator('#upcoming')).toBeHidden();
  await page.goto(link);
  await expect(title(page)).toHaveText('Tu cita está cancelada');
});

test('wrong and expired links get one message, and are forgotten', async ({ page }) => {
  const { link } = await booked(page);
  for (const hash of ['', '#hello', `#${'0'.repeat(64)}`]) {
    await page.goto('about:blank');
    await page.goto(`${MANAGE}${hash}`);
    await expect(page.getByRole('alert')).toContainText('Este enlace no abre ninguna cita');
    await expect(page.locator('#step-view')).toBeHidden();
    await expect(page.getByRole('link', { name: 'Reservar una cita' })).toBeVisible();
  }
  // The server stops accepting a remembered one.
  await page.route(VIEW, (route) =>
    route.fulfill({ status: 401, json: { error: { code: 'invalid_manage_token', message: '' } } }),
  );
  await page.goto(link);
  await expect(page.getByRole('alert')).toContainText('Este enlace no abre ninguna cita');
  await page.goto(PAGE);
  await expect(page.locator('#upcoming')).toBeHidden();
});

test('another link in the same tab opens another booking', async ({ page }) => {
  const first = await booked(page);
  const second = await booked(page, 4);
  await page.goto(first.link);
  await expect(page.locator('#booking')).toContainText(clock(first.start));
  await page.evaluate((link) => (location.hash = link.split('#')[1] ?? ''), second.link);
  await expect(page.locator('#booking')).toContainText(clock(second.start));
});

test('a late answer belongs to the link that asked for it', async ({ page }) => {
  const first = await booked(page);
  const second = await booked(page, 4);
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route(`${VIEW}/cancel`, async (route) => {
    const response = await route.fetch();
    await held;
    await route.fulfill({ response });
  });
  await page.goto(first.link);
  await page.locator('#cancel').click();
  await page.locator('#cancel-yes').click();
  await page.evaluate((link) => (location.hash = link.split('#')[1] ?? ''), second.link);
  await expect(page.locator('#booking')).toContainText(clock(second.start));
  const answered = page.waitForResponse(`${VIEW}/cancel`);
  release();
  await answered;
  await page.waitForTimeout(200);
  await expect(title(page)).toHaveText('Tu cita está confirmada');
  await expect(page.locator('#booking')).toContainText(clock(second.start));
  const saved = await page.evaluate(
    () => (JSON.parse(localStorage.getItem('tempro:demo') ?? '') as { bookings: object[] }).bookings,
  );
  expect(saved).toHaveLength(1);
  expect(saved[0]).toMatchObject({ start: second.start, token: second.link.split('#')[1] });
});

test('late changes are explained', async ({ page }) => {
  const { link } = await booked(page);
  await page.goto(link);
  await page.route(`${VIEW}/*`, (route) =>
    route.fulfill({ status: 409, json: { error: { code: 'notice_too_short', message: '' } } }),
  );
  await page.locator('#cancel').click();
  await page.locator('#cancel-yes').click();
  await expect(page.getByRole('alert')).toContainText('Ya es tarde');
  await expect(title(page)).toHaveText('Tu cita está confirmada');
});

test('a time taken while moving is replaced', async ({ page }) => {
  const { link } = await booked(page);
  await page.goto(link);
  await page.locator('#move').click();
  const wanted = await chooseTime(page, 2);
  // Never on the grid of the business, so it is not the time just chosen.
  const left = `${wanted.slice(0, 10)}T13:05:00${wanted.slice(19)}`;
  await page.route(
    `${VIEW}/reschedule`,
    (route) =>
      route.fulfill({
        status: 409,
        json: {
          error: {
            code: 'slot_unavailable',
            message: '',
            openings: { date: wanted.slice(0, 10), starts: [left] },
          },
        },
      }),
    { times: 1 },
  );
  await next(page);
  await expect(page.getByRole('alert')).toContainText('Alguien acaba de reservar esa hora');
  await expect(times(page)).toHaveCount(1);
  await expect(times(page).first()).toHaveValue(left);
  await expect(page.locator('#summary')).toBeHidden();
});

test('what is no longer offered can be cancelled but not moved', async ({ page }) => {
  const { link } = await booked(page);
  await page.route(VIEW, async (route) => {
    const response = await route.fetch();
    const json = (await response.json()) as { service: { id: string } };
    json.service.id = '00000000-0000-4000-8000-000000000000';
    await route.fulfill({ response, json });
  });
  await page.goto(`${link}&move`);
  await expect(page.locator('#view-note')).toContainText('Aún puedes cancelar');
  await expect(page.locator('#move')).toBeHidden();
  await page.locator('#cancel').click();
  await page.locator('#cancel-yes').click();
  await expect(title(page)).toHaveText('Tu cita está cancelada');
});

test('a booking that cannot be loaded can be asked for again', async ({ page }) => {
  const { link } = await booked(page);
  await page.route(VIEW, (route) => route.abort(), { times: 1 });
  await page.goto(link);
  await expect(page.getByRole('alert')).toContainText('No hay conexión');
  await page.getByRole('button', { name: 'Volver a intentarlo' }).click();
  await expect(title(page)).toHaveText('Tu cita está confirmada');
  await expect(page.getByRole('alert')).toBeHidden();
});

test('nothing scrolls sideways while managing on a narrow phone', async ({ page }) => {
  const { link } = await booked(page);
  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto(link);
  await expect(title(page)).toBeVisible();
  await expectNoSidewaysScroll(page);
  await page.locator('#cancel').click();
  await expectNoSidewaysScroll(page);
  await page.goBack();
  await page.locator('#move').click();
  await chooseTime(page);
  await expectNoSidewaysScroll(page);
});
