import {
  test as base,
  expect,
  Page,
  request as playwrightRequest,
} from '@playwright/test';
import { ApiClient } from './api';
import { BackendServer, TEST_CREDENTIALS } from './server';

interface E2EFixtures {
  server: BackendServer;
  api: ApiClient;
  allowConsoleError: (pattern: RegExp | string) => void;
  strictPageErrors: void;
}

export const test = base.extend<E2EFixtures>({
  server: async ({}, use, testInfo) => {
    const server = await BackendServer.start();
    try {
      await use(server);
    } finally {
      if (testInfo.status !== testInfo.expectedStatus) {
        const logs = server.getLogs();
        if (logs.trim()) {
          await testInfo.attach('backend-logs', {
            body: logs,
            contentType: 'text/plain',
          });
        }
      }
      await server.stop();
    }
  },

  baseURL: async ({ server }, use) => {
    await use(server.baseUrl);
  },

  api: async ({ server }, use) => {
    const ctx = await playwrightRequest.newContext({
      baseURL: server.baseUrl,
      ignoreHTTPSErrors: true,
    });
    try {
      await use(new ApiClient(ctx));
    } finally {
      await ctx.dispose();
    }
  },

  allowConsoleError: async ({}, use) => {
    const patterns: Array<RegExp | string> = [];
    const fn = (pattern: RegExp | string) => {
      patterns.push(pattern);
    };
    (fn as unknown as { patterns: Array<RegExp | string> }).patterns = patterns;
    await use(fn);
  },

  strictPageErrors: [
    async ({ page, allowConsoleError }, use) => {
      const patterns = (
        allowConsoleError as unknown as { patterns: Array<RegExp | string> }
      ).patterns;
      const errors: string[] = [];

      const isAllowed = (msg: string) =>
        patterns.some((p) =>
          typeof p === 'string' ? msg.includes(p) : p.test(msg),
        );

      page.on('pageerror', (err) => {
        const text = `pageerror: ${err.stack || err.message}`;
        if (!isAllowed(text)) {
          errors.push(text);
        }
      });

      page.on('console', (msg) => {
        if (msg.type() === 'error') {
          const text = `console.error: ${msg.text()}`;
          if (!isAllowed(text)) {
            errors.push(text);
          }
        }
      });

      await use();

      expect(
        errors,
        `Unexpected browser errors:\n${errors.join('\n')}`,
      ).toEqual([]);
    },
    { auto: true },
  ],
});

export { expect, TEST_CREDENTIALS };

export async function loginAsUser(
  page: Page,
  username: string,
  password: string,
) {
  await page.goto('/');
  await page.getByPlaceholder('Username').fill(username);
  await page.getByPlaceholder('Password').fill(password);
  await page.getByRole('button', { name: 'Login' }).click();
  await expect(page.getByRole('heading', { name: 'Contestants' })).toBeVisible();
}

export async function loginAsAdmin(
  page: Page,
  password: string = TEST_CREDENTIALS.adminPassword,
) {
  await page.goto('/admin');
  await page.getByPlaceholder('Admin Password').fill(password);
  await page.getByRole('button', { name: 'Login' }).click();
  await expect(
    page.getByRole('heading', { name: 'Users Overview' }),
  ).toBeVisible();
}

export async function loginAsStaff(
  page: Page,
  password: string = TEST_CREDENTIALS.staffPassword,
) {
  await page.goto('/staff');
  await page.getByPlaceholder('Staff Password').fill(password);
  await page.getByRole('button', { name: 'Login' }).click();
  await expect(page.getByRole('heading', { name: 'Staff Panel' })).toBeVisible();
}
