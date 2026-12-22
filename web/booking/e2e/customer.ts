// What a customer does on the pages, and what the tests ask about them.

import { AxeBuilder } from '@axe-core/playwright';
import { expect, type Page } from '@playwright/test';

export const PAGE = '/b/demo';
export const BOOKINGS = '**/v1/businesses/demo/bookings';
export const AVAILABILITY = '**/v1/businesses/demo/availability?*';

let phones = Date.now() % 10_000_000;
/** A phone nobody has used: each one may hold only two bookings. */
export const newPhone = () => `6${String((phones += 1)).padStart(8, '0')}`;

export const title = (page: Page) => page.getByRole('heading', { level: 2 }).last();

export async function chooseService(page: Page, name = 'Haircut') {
  await page.getByRole('button', { name: new RegExp(`^${name}\\s*[\\d¥]`) }).click();
}

export async function chooseStaff(page: Page, name: string) {
  await page.locator('#staff').getByRole('button', { name }).click();
}

export const times = (page: Page) => page.locator('#times').getByRole('radio');

/** Enough for the tests that need several times of one day. */
const ROOM = 8;

/**
 * Chooses in the next week: far enough for any notice, whatever the time is
 * now. The tests share an agenda and some weekdays are short, so it takes the
 * first day with room. Returns the chosen instant.
 */
export async function chooseTime(page: Page, index = 0) {
  await expect(times(page).first()).toBeVisible();
  const week = await page.locator('#week').textContent();
  await page.locator('#later').click();
  await expect(page.locator('#week')).not.toHaveText(week ?? '');
  for (const day of await page.locator('#days input:enabled').all()) {
    await day.check();
    if ((await times(page).count()) >= ROOM) break;
  }
  const time = times(page).nth(index);
  await time.check();
  return time.inputValue();
}

export async function fillDetails(page: Page, phone = newPhone()) {
  await page.locator('#name').fill('Ana María López');
  await page.locator('#phone').fill(phone);
  return phone;
}

export const next = (page: Page) => page.locator('#next').click();
export const confirm = (page: Page) => page.locator('#confirm').click();

/** From the first step to the form. Returns the chosen instant. */
export async function reachDetails(page: Page, staff = 'Marta', index = 0) {
  await page.goto(PAGE);
  await chooseService(page);
  await chooseStaff(page, staff);
  const start = await chooseTime(page, index);
  await next(page);
  await expect(page.locator('#name')).toBeVisible();
  return start;
}

export async function book(page: Page, staff = 'Marta', index = 0) {
  const start = await reachDetails(page, staff, index);
  const phone = await fillDetails(page);
  await confirm(page);
  await expect(page.locator('#title-done')).toBeFocused();
  return { start, phone };
}

/** `10:30` of an instant written in the time of the business. */
export const clock = (instant: string) => instant.slice(11, 16);

export async function expectAccessible(page: Page) {
  const { violations } = await new AxeBuilder({ page }).analyze();
  const found = violations.map(({ id, impact, nodes }) => ({
    id,
    impact,
    nodes: nodes.map((node) => node.failureSummary),
  }));
  expect(found).toEqual([]);
}

export async function expectNoSidewaysScroll(page: Page) {
  const wider = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(wider).toBe(0);
}
