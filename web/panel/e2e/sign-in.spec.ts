import { expect } from '@playwright/test';

import {
  askForCode,
  codeInput,
  emailInput,
  newMember,
  readCode,
  signIn,
  test,
  title,
} from './member.ts';

test('the owner signs in with the code of the email, and stays after a reload', async ({
  page,
  context,
}) => {
  await signIn(page, 'owner@example.com');
  await expect(title(page)).toHaveText('Demo Barbershop');
  await expect(title(page)).toBeFocused();
  await expect(page).toHaveURL('/panel/demo');
  await expect(page.getByRole('banner')).toContainText('Owner');
  await expect(page.getByRole('banner')).toContainText('owner@example.com');

  await page.reload();
  await expect(title(page)).toHaveText('Demo Barbershop');
  await expect(emailInput(page)).toBeHidden();

  // Out of reach of any script, and nothing else is kept.
  const cookies = await context.cookies();
  expect(cookies.map(({ httpOnly }) => httpOnly)).toEqual([true, true]);
  const stored = await page.evaluate(() => [
    document.cookie,
    localStorage.length,
    sessionStorage.length,
  ]);
  expect(stored).toEqual(['', 0, 0]);
});

test('a wrong code can be corrected', async ({ page }) => {
  const email = newMember('demo');
  await page.goto('/panel/');
  await askForCode(page, email);
  const right = await readCode(email);
  await codeInput(page).fill(right === '000000' ? '000001' : '000000');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page.getByRole('alert')).toContainText('That code does not work.');
  await expect(codeInput(page)).toBeFocused();
  await codeInput(page).fill(` ${right.slice(0, 3)} ${right.slice(3)} `);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(title(page)).toHaveText('Demo Barbershop');
});

test('a reload while the code arrives does not lose it', async ({ page }) => {
  const email = newMember('demo');
  await page.goto('/panel/');
  await askForCode(page, email);
  await page.reload();
  await expect(codeInput(page)).toBeFocused();
  await expect(codeInput(page)).toHaveAccessibleDescription(new RegExp(`If ${email} belongs`));
  await codeInput(page).fill(await readCode(email));
  await codeInput(page).press('Enter');
  await expect(title(page)).toHaveText('Demo Barbershop');
  await expect.poll(() => page.evaluate(() => sessionStorage.length)).toBe(0);
});

test('only the newest code works', async ({ page }) => {
  const email = newMember('demo');
  await page.goto('/panel/');
  await askForCode(page, email);
  const first = await readCode(email);
  // Before it has a text, or it would not be announced.
  await expect(page.getByRole('status')).toHaveCount(1);
  await page.getByRole('button', { name: 'Send another code' }).click();
  await expect(page.getByRole('status')).toContainText('Only the newest one works.');
  const second = await readCode(email, 2);
  if (first !== second) {
    await codeInput(page).fill(first);
    await codeInput(page).press('Enter');
    await expect(page.getByRole('alert')).toBeVisible();
  }
  await codeInput(page).fill(second);
  await codeInput(page).press('Enter');
  await expect(title(page)).toHaveText('Demo Barbershop');
});

test('an email that is of no member looks the same', async ({ page }) => {
  await page.goto('/panel/');
  await askForCode(page, 'nobody@mail.example');
  await expect(codeInput(page)).toHaveAccessibleDescription(/If nobody@mail\.example belongs/);
});

test('signing out ends the session', async ({ page }) => {
  await signIn(page, newMember('demo'));
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(emailInput(page)).toBeFocused();
  await expect(page.getByText('You signed out.')).toBeVisible();
  await expect(page).toHaveURL('/panel/');
  await page.goto('/panel/demo');
  await expect(emailInput(page)).toBeVisible();
});

test('signing out everywhere ends the session of another browser', async ({ page, browser }) => {
  const email = newMember('demo');
  await signIn(page, email);
  const other = await browser.newContext();
  try {
    const second = await other.newPage();
    await second.goto('/panel/');
    await askForCode(second, email);
    await codeInput(second).fill(await readCode(email, 2));
    await codeInput(second).press('Enter');
    await expect(title(second)).toHaveText('Demo Barbershop');

    const everywhere = second.getByRole('button', { name: 'Sign out everywhere' });
    await everywhere.click();
    const dialog = second.getByRole('dialog');
    await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused();
    await second.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(everywhere).toBeFocused();
    await everywhere.click();
    await dialog.getByRole('button', { name: 'Sign out everywhere' }).click();
    await expect(second.getByText('You signed out on every device.')).toBeVisible();
  } finally {
    await other.close();
  }

  // The first one finds out with its next request.
  await page.getByRole('button', { name: 'Sign out everywhere' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Sign out everywhere' }).click();
  await expect(emailInput(page)).toBeFocused();
  await expect(page.getByText('Your session had already ended')).toBeVisible();
});

test('a tab left open does not sign out somebody else', async ({ page, context }) => {
  const [ana, bea] = [newMember('demo'), newMember('demo')];
  await signIn(page, ana);
  const second = await context.newPage();
  await second.goto('/panel/');
  await second.getByRole('button', { name: 'Sign out', exact: true }).click();
  await askForCode(second, bea);
  await codeInput(second).fill(await readCode(bea));
  await codeInput(second).press('Enter');
  await expect(second.getByRole('banner')).toContainText(bea);

  await expect(page.getByRole('banner')).toContainText(ana);
  await page.getByRole('button', { name: 'Sign out everywhere' }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Sign out everywhere' }).click();
  await expect(page.getByRole('alert')).toContainText(`now signed in as ${bea}`);
  await expect(page.getByRole('banner')).toContainText(bea);
  await expect(title(page)).toBeFocused();
  await second.reload();
  await expect(second.getByRole('banner')).toContainText(bea);

  // Once she signs out, the first tab finds out when somebody looks at it.
  await second.getByRole('button', { name: 'Sign out', exact: true }).click();
  await expect(emailInput(second)).toBeVisible();
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await expect(page.getByText('Your session ended. Sign in again.')).toBeVisible();
});

test('a business of somebody else looks like one that does not exist', async ({ page }) => {
  await signIn(page, newMember('demo'), '/panel/luna');
  const seen: (string | null)[] = [];
  for (const slug of ['luna', 'nowhere']) {
    await page.goto(`/panel/${slug}`);
    await expect(title(page)).toHaveText('We cannot open this page');
    seen.push(await page.getByRole('main').textContent());
  }
  expect(seen[0]).toBe(seen[1]);
  await page.getByRole('link', { name: 'Back to your business' }).click();
  await expect(title(page)).toHaveText('Demo Barbershop');
});

test('somebody with several businesses chooses one', async ({ page }) => {
  await signIn(page, newMember('demo', 'luna'));
  await page.getByRole('link', { name: 'Luna Salon Admin' }).click();
  await expect(title(page)).toHaveText('Luna Salon');
  await expect(page).toHaveURL('/panel/luna');
  await page.goBack();
  await expect(title(page)).toHaveText('Choose a business');
});

test('an outage is not a session that ended', async ({ page }) => {
  await signIn(page, newMember('demo'));
  await page.route('**/v1/panel/session', (route) => route.abort(), { times: 1 });
  await page.reload();
  await expect(title(page)).toHaveText('The panel is not available');
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(title(page)).toHaveText('Demo Barbershop');
});
