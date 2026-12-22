import { type Locator, type Page, expect, test } from '@playwright/test';

import {
  chooseService,
  chooseStaff,
  chooseTime,
  confirm,
  expectAccessible,
  fillDetails,
  newPhone,
  next,
  title,
} from './customer.ts';
import { SPANISH, VERIFIED } from './servers.ts';

for (const colorScheme of ['light', 'dark'] as const) {
  test.describe(colorScheme, () => {
    test.use({ colorScheme });

    test('every step of booking and managing is accessible', async ({ page }) => {
      await page.goto('/b/demo');
      await expectAccessible(page);
      await chooseService(page);
      await expectAccessible(page);
      await chooseStaff(page, 'Marta');
      await chooseTime(page);
      await expectAccessible(page);
      await next(page);
      await confirm(page);
      await expect(page.locator('#name-error')).toBeVisible();
      await expectAccessible(page);
      await fillDetails(page);
      await page.route('**/bookings', (route) => route.abort(), { times: 1 });
      await confirm(page);
      await expect(page.getByRole('alert')).toBeVisible();
      await expectAccessible(page);
      await confirm(page);
      await expect(page.locator('#title-done')).toBeVisible();
      await expectAccessible(page);
      await page.getByRole('button', { name: 'Reservar otra cita' }).click();
      await expect(page.locator('#upcoming')).toBeVisible();
      await expectAccessible(page);

      await page.locator('#upcoming').getByRole('link', { name: 'Cambiar' }).click();
      await chooseTime(page);
      await expectAccessible(page);
      await page.goBack();
      await expect(page.locator('#step-view')).toBeVisible();
      await expectAccessible(page);
      await page.locator('#cancel').click();
      await expectAccessible(page);
      await page.locator('#cancel-yes').click();
      await expect(title(page)).toHaveText('Tu cita está cancelada');
      await expectAccessible(page);
    });

    test('so are the problems and the English page', async ({ page }) => {
      for (const url of [`${SPANISH}/b/nobody`, `${SPANISH}/b/demo/booking`, `${VERIFIED}/b/demo`]) {
        await page.goto(url);
        await expectAccessible(page);
      }
    });
  });
}

/** Presses Tab until `target` has the focus. */
async function tabTo(page: Page, target: Locator) {
  for (let presses = 0; presses < 40; presses += 1) {
    await page.keyboard.press('Tab');
    if (await target.evaluate((node) => node === document.activeElement)) return;
  }
  throw new Error(`the keyboard does not reach ${target.toString()}`);
}

test('the keyboard is enough to book', async ({ page }) => {
  await page.goto('/b/demo');
  await tabTo(page, page.getByRole('button', { name: /^Haircut\s*15/ }));
  await page.keyboard.press('Enter');
  await expect(page.locator('#title-staff')).toBeFocused();
  await tabTo(page, page.locator('#staff').getByRole('button', { name: 'Luis' }));
  await page.keyboard.press('Enter');
  await expect(page.locator('#title-time')).toBeFocused();
  await expect(page.locator('#times input').first()).toBeVisible();
  await tabTo(page, page.locator('#later'));
  await page.keyboard.press('Enter');
  await expect(page.locator('#later')).toBeFocused();
  await expect(page.locator('#earlier')).toHaveAttribute('aria-disabled', 'false');
  await tabTo(page, page.locator('#days input:checked'));
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('#days input:checked')).toBeFocused();
  await tabTo(page, page.locator('#times input').first());
  await page.keyboard.press('Space');
  await page.keyboard.press('ArrowRight');
  await expect(page.locator('#times input').nth(1)).toBeChecked();
  await tabTo(page, page.locator('#next'));
  await page.keyboard.press('Enter');
  await expect(page.locator('#title-details')).toBeFocused();
  await tabTo(page, page.locator('#name'));
  await page.keyboard.type('Ana');
  await page.keyboard.press('Tab');
  await page.keyboard.type(newPhone());
  await page.keyboard.press('Enter');
  await expect(page.locator('#title-done')).toBeFocused();
});
