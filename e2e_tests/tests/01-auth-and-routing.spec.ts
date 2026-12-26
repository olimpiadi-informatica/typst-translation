import { seedBasicContest } from '../helpers/api';
import {
  expect,
  loginAsAdmin,
  loginAsStaff,
  loginAsUser,
  test,
} from '../helpers/fixtures';

test.describe('Auth, roles, routing & impersonation', () => {
  test('invalid credentials show error and keep user on login page', async ({
    page,
    api,
    allowConsoleError,
  }) => {
    allowConsoleError('status of 403');
    allowConsoleError('Login failed: Forbidden');
    await seedBasicContest(api);

    await page.goto('/');
    await page.getByPlaceholder('Username').fill('alice');
    await page.getByPlaceholder('Password').fill('wrong-password');
    await page.getByRole('button', { name: 'Login' }).click();
    await expect(page.getByText(/Login failed/)).toBeVisible();
    await expect(page.getByPlaceholder('Username')).toBeVisible();

    await page.goto('/admin');
    await page.getByPlaceholder('Admin Password').fill('wrong-admin');
    await page.getByRole('button', { name: 'Login' }).click();
    await expect(page.getByText(/Login failed/)).toBeVisible();
    await expect(page.getByPlaceholder('Admin Password')).toBeVisible();

    await page.goto('/staff');
    await page.getByPlaceholder('Staff Password').fill('wrong-staff');
    await page.getByRole('button', { name: 'Login' }).click();
    await expect(page.getByText(/Login failed/)).toBeVisible();
    await expect(page.getByPlaceholder('Staff Password')).toBeVisible();
  });

  test('user login persists across reload and logout clears session', async ({
    page,
    api,
  }) => {
    const seed = await seedBasicContest(api);

    await loginAsUser(page, seed.alice.username, seed.alice.password);
    await expect(page.locator('header code', { hasText: 'alice' })).toBeVisible();
    await expect(page.getByText('Alice One')).toBeVisible();

    await page.reload();
    await expect(page.getByRole('heading', { name: 'Contestants' })).toBeVisible();
    await expect(page.getByText('Alice One')).toBeVisible();

    await page.evaluate(() => {
      window.sessionStorage.setItem('session_token', '"stale-token"');
    });
    await page.getByRole('button', { name: 'Logout' }).click();
    await expect(page.getByPlaceholder('Username')).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(() => window.sessionStorage.getItem('session_token')),
      )
      .toBeNull();

    await page.reload();
    await expect(page.getByPlaceholder('Username')).toBeVisible();
  });

  test('unknown routes show 404 page with Home link', async ({ page, api }) => {
    const seed = await seedBasicContest(api);
    await loginAsUser(page, seed.alice.username, seed.alice.password);

    await page.goto('/this-route-does-not-exist');
    await expect(page.getByRole('heading', { name: '404' })).toBeVisible();
    await page.getByRole('link', { name: 'Go to Home' }).click();
    await expect(page.getByRole('heading', { name: 'Contestants' })).toBeVisible();
  });

  test('admin impersonation switches active delegation cleanly without stale state', async ({
    page,
    api,
  }) => {
    await seedBasicContest(api);
    await loginAsAdmin(page);

    const aliceRow = page.locator('tbody tr', { hasText: 'alice' }).first();
    await aliceRow.getByRole('button', { name: 'Impersonate' }).click();
    await expect(page.getByText('Impersonating:')).toBeVisible();
    await expect(
      page.locator('code', { hasText: 'alice' }).first(),
    ).toBeVisible();

    await page.getByRole('link', { name: 'Open Home' }).click();
    await expect(page.getByText('Alice One')).toBeVisible();
    await expect(page.getByText('Bob One')).toHaveCount(0);

    await page.goto('/admin');
    await expect(
      page.getByRole('heading', { name: 'Users Overview' }),
    ).toBeVisible();
    const bobRow = page.locator('tbody tr', { hasText: 'bob' }).first();
    await bobRow.getByRole('button', { name: 'Impersonate' }).click();
    await expect(
      page.locator('code', { hasText: 'bob' }).first(),
    ).toBeVisible();

    await page.getByRole('link', { name: 'Open Home' }).click();
    await expect(page.getByText('Bob One')).toBeVisible();
    await expect(page.getByText('Alice One')).toHaveCount(0);
  });

  test('password rotation invalidates existing user session and enables new password', async ({
    browser,
    server,
    page,
    api,
  }) => {
    const seed = await seedBasicContest(api);

    // User logs in on a separate browser context.
    const userCtx = await browser.newContext({
      baseURL: server.baseUrl,
      ignoreHTTPSErrors: true,
    });
    const userPage = await userCtx.newPage();
    try {
      await loginAsUser(userPage, seed.alice.username, seed.alice.password);

      // Admin logs in, impersonates alice, and rotates alice's password via JSONL upload.
      await loginAsAdmin(page);

      const aliceRow = page.locator('tbody tr', { hasText: 'alice' }).first();
      await aliceRow.getByRole('button', { name: 'Impersonate' }).click();
      await expect(page.getByText('Impersonating:')).toBeVisible();

      const passwordCard = page.locator('.card', {
        hasText: 'Update Passwords (JSONL)',
      });
      await passwordCard.locator('input[type="file"]').setInputFiles({
        name: 'passwords.jsonl',
        mimeType: 'application/json',
        buffer: Buffer.from(
          JSON.stringify({ username: 'alice', password: 'alice-new-password' }) +
            '\n',
        ),
      });
      await passwordCard.getByRole('button', { name: 'Update' }).click();
      await expect(page.getByText('Passwords updated.')).toBeVisible();
      await expect(page.getByText('alice-new-password')).toBeVisible();

      // Impersonation clears immediately without reload while admin stays logged in.
      await expect(page.getByText('Impersonating:')).toHaveCount(0);
      await page.reload();
      await expect(
        page.getByRole('heading', { name: 'Users Overview' }),
      ).toBeVisible();
      await expect(page.getByText('Impersonating:')).toHaveCount(0);

      // Alice's old session clears immediately on 401 LoginInvalidated without reloading.
      await userPage
        .locator('.card', { hasText: 'Languages' })
        .locator('input[type="checkbox"]')
        .first()
        .click();
      await expect(userPage.getByPlaceholder('Username')).toBeVisible();

      // New password works for alice.
      await loginAsUser(userPage, 'alice', 'alice-new-password');
    } finally {
      await userCtx.close();
    }
  });

  test('staff login accesses printing panel', async ({ page, api }) => {
    await seedBasicContest(api);
    await loginAsStaff(page);
    await expect(page.getByRole('heading', { name: 'Day 1' })).toBeVisible();
  });
});
