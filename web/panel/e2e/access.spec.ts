import { expect } from '@playwright/test';

import {
  askForCode,
  codeInput,
  emailInput,
  expectAccessible,
  expectToFit,
  newMember,
  readCode,
  test,
  title,
} from './member.ts';

for (const colorScheme of ['light', 'dark'] as const) {
  test.describe(colorScheme, () => {
    test.use({ colorScheme, locale: 'es-ES', viewport: { width: 320, height: 640 } });

    test('every screen is accessible and fits in a small phone', async ({ page }) => {
      const check = async () => {
        await expectAccessible(page);
        await expectToFit(page);
      };
      const email = newMember('demo', 'luna');
      await page.goto('/panel/nowhere');
      await expect(page.locator('html')).toHaveAttribute('lang', 'es');
      await emailInput(page).fill('ana@');
      await page.getByRole('button', { name: 'Enviar código' }).click();
      await expect(page.getByRole('alert')).toHaveText('Revisa el correo electrónico.');
      await check();
      await askForCode(page, email);
      await check();
      await codeInput(page).fill(await readCode(email));
      await codeInput(page).press('Enter');
      await expect(title(page)).toHaveText('No podemos abrir esta página');
      await check();
      await page.getByRole('link', { name: 'Volver a tus negocios' }).click();
      await expect(title(page)).toHaveText('Elige un negocio');
      await check();
      await page.getByRole('link', { name: /Demo Barbershop/ }).click();
      await expect(title(page)).toHaveText('Demo Barbershop');
      await check();
      await page.getByRole('button', { name: /en todos los dispositivos/ }).click();
      await expect(page.getByRole('dialog')).toBeVisible();
      await check();
    });
  });
}

test('the keyboard is enough, and shows where it is', async ({ page }) => {
  const email = newMember('demo');
  await page.goto('/panel/');
  await expect(emailInput(page)).toBeFocused();
  await page.keyboard.type(email);
  await page.keyboard.press('Tab');
  const send = page.getByRole('button', { name: 'Send code' });
  await expect(send).toBeFocused();
  await expect(send).toHaveCSS('outline-style', 'solid');
  await page.keyboard.press('Enter');
  await expect(codeInput(page)).toBeFocused();
  await page.keyboard.type(await readCode(email));
  await page.keyboard.press('Enter');
  await expect(title(page)).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: 'Sign out', exact: true })).toBeFocused();
});
