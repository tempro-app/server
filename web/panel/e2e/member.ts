// Who signs in to the panel, and how.

import { randomBytes } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';

import { AxeBuilder } from '@axe-core/playwright';
import { test as base, expect, type Page } from '@playwright/test';

import { codeFor } from './mail.ts';
import { files } from './servers.ts';

/** Every test also checks that the page works under its strict policy. */
export const test = base.extend<{ policy: undefined }>({
  policy: [
    async ({ page }, use) => {
      const problems: string[] = [];
      page.on('pageerror', (error) => problems.push(error.message));
      page.on('console', (message) => {
        if (message.text().includes('Content Security Policy')) problems.push(message.text());
      });
      await use(undefined);
      expect(problems).toEqual([]);
    },
    { auto: true },
  ],
});

/** Adds a business called Luna Salon, once. */
function addLuna(database: DatabaseSync) {
  if (database.prepare("SELECT 1 FROM business_slugs WHERE slug = 'luna'").get()) return;
  const id = randomBytes(16);
  database.prepare('INSERT INTO tenants (id) VALUES (?)').run(id);
  database.exec('CREATE TEMP TABLE luna AS SELECT * FROM business_settings');
  database.prepare("UPDATE luna SET tenant_id = ?, name = 'Luna Salon'").run(id);
  database.exec('INSERT INTO business_settings SELECT * FROM luna');
  database.prepare("INSERT INTO business_slugs (slug, tenant_id) VALUES ('luna', ?)").run(id);
}

/** A new member, because each email may ask for only 5 codes an hour. */
export function newMember(...slugs: ('demo' | 'luna')[]) {
  const email = `m${randomBytes(6).toString('hex')}@mail.example`;
  const database = new DatabaseSync(files().database, { timeout: 5_000 });
  try {
    addLuna(database);
    const add = database.prepare(
      `INSERT INTO members (tenant_id, id, email, role)
       SELECT tenant_id, ?, ?, 'admin' FROM business_slugs WHERE slug = ?`,
    );
    for (const slug of slugs) add.run(randomBytes(16), email, slug);
  } finally {
    database.close();
  }
  return email;
}

export const emailInput = (page: Page) => page.getByLabel(/^(Email|Correo electrónico)$/);
export const codeInput = (page: Page) => page.getByLabel(/^(6-digit code|Código de 6 cifras)$/);
export const title = (page: Page) => page.getByRole('heading', { level: 1 });

export const readCode = (email: string, count = 1) => codeFor(files().mail, email, count);

export async function askForCode(page: Page, email: string) {
  await emailInput(page).fill(email);
  await emailInput(page).press('Enter');
  await expect(codeInput(page)).toBeFocused();
}

export async function signIn(page: Page, email: string, path = '/panel/') {
  await page.goto(path);
  await askForCode(page, email);
  await codeInput(page).fill(await readCode(email));
  await codeInput(page).press('Enter');
  await expect(codeInput(page)).toBeHidden();
}

export async function expectAccessible(page: Page) {
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations.map(({ id, nodes }) => [id, nodes.map(({ html }) => html)])).toEqual([]);
}

/** Nothing is cut or needs scrolling sideways. */
export async function expectToFit(page: Page) {
  const extra = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(extra).toBe(0);
}
