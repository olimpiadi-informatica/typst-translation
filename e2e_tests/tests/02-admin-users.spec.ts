import { seedBasicContest } from '../helpers/api';
import { expect, loginAsAdmin, test } from '../helpers/fixtures';

test.describe('Admin Users page', () => {
  test('bulk import users, update budgets, add language, edit contestant, and toggle finalization', async ({
    page,
    api,
    allowConsoleError,
  }) => {
    allowConsoleError('Invalid budget amount.');
    await seedBasicContest(api);
    await api.createContest('Day 2');

    await loginAsAdmin(page);

    // 1. Bulk import a new user via JSONL upload.
    const bulkCard = page.locator('.card', {
      hasText: 'Bulk Import Users (JSONL)',
    });
    const jsonl =
      JSON.stringify({
        username: 'carol',
        languages: ['DE'],
        contestants: [
          { name: 'Carol Alpha', code: 'DEU-1', online_bit: true },
        ],
      }) + '\n';
    await bulkCard.locator('input[type="file"]').setInputFiles({
      name: 'users.jsonl',
      mimeType: 'application/json',
      buffer: Buffer.from(jsonl),
    });
    await bulkCard.getByRole('button', { name: 'Import' }).click();
    await expect(page.getByText('Bulk import successful!')).toBeVisible();

    const carolRow = () => page.locator('tbody tr', { hasText: 'carol' }).first();
    await expect(carolRow()).toBeVisible();
    await expect(carolRow().locator('.badge', { hasText: 'DE' })).toBeVisible();

    // 2. Reject invalid budget without overwriting, then set individual budget for carol.
    const budgetInput = carolRow().locator('td').nth(4).locator('input');
    await budgetInput.fill('abc');
    await carolRow().locator('td').nth(4).getByRole('button', { name: 'Set' }).click();
    await expect(page.getByText('Invalid budget amount.')).toBeVisible();
    await budgetInput.fill('12.50');
    await carolRow().locator('td').nth(4).getByRole('button', { name: 'Set' }).click();
    await expect(page.getByText('Budget updated.')).toBeVisible();
    await expect(carolRow().getByText('Rem: $12.50')).toBeVisible();

    // 3. Set everyone's budget.
    const allBudgetsCard = page.locator('.card', {
      hasText: "Set Everyone's Budget",
    });
    await allBudgetsCard.locator('input[type="text"]').fill('7.25');
    await allBudgetsCard.getByRole('button', { name: 'Set' }).click();
    await expect(page.getByText('Updated budget for all users.')).toBeVisible();
    await expect(carolRow().getByText('Rem: $7.25')).toBeVisible();
    await expect(
      page.locator('tbody tr', { hasText: 'alice' }).first().getByText('Rem: $7.25'),
    ).toBeVisible();

    // 4. Add a language to carol.
    await carolRow().getByPlaceholder('code').fill('DE_CH');
    await carolRow().getByRole('button', { name: 'Add language' }).click();
    await expect(page.getByText('Language added.')).toBeVisible();
    await expect(
      carolRow().locator('.badge', { hasText: 'DE_CH' }),
    ).toBeVisible();

    // 5. Expand carol row and edit contestant details.
    await carolRow().locator('td').first().locator('button').click();
    await expect(page.getByText('Contestants Management')).toBeVisible();
    const innerRow = page.locator('table table tbody tr').first();
    await expect(innerRow).toBeVisible();
    const codeInput = innerRow.locator('input[type="text"]').nth(0);
    const nameInput = innerRow.locator('input[type="text"]').nth(1);
    const onlineCheckbox = innerRow.locator('input[type="checkbox"]');
    await expect(codeInput).toHaveValue('DEU-1');
    await expect(nameInput).toHaveValue('Carol Alpha');
    await expect(onlineCheckbox).toBeChecked();

    await codeInput.fill('DEU-9');
    await nameInput.fill('Carol Renamed');
    await onlineCheckbox.uncheck();
    const overviewAfterSave = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/admin/users/overview') &&
        res.status() === 200,
    );
    await innerRow.getByRole('button', { name: 'Save' }).click();
    await expect(page.getByText('Contestant updated.')).toBeVisible();
    await overviewAfterSave;
    // Saving a contestant edit keeps the expanded row mounted across refetch.
    await expect(page.getByText('Contestants Management')).toBeVisible();
    await expect(codeInput).toHaveValue('DEU-9');
    await expect(nameInput).toHaveValue('Carol Renamed');
    await expect(onlineCheckbox).not.toBeChecked();

    // Reload and verify contestant edits persisted.
    await page.reload();
    await expect(
      page.getByRole('heading', { name: 'Users Overview' }),
    ).toBeVisible();
    await carolRow().locator('td').first().locator('button').click();
    const reloadedInnerRow = page.locator('table table tbody tr').first();
    await expect(
      reloadedInnerRow.locator('input[type="text"]').nth(0),
    ).toHaveValue('DEU-9');
    await expect(
      reloadedInnerRow.locator('input[type="text"]').nth(1),
    ).toHaveValue('Carol Renamed');
    await expect(
      reloadedInnerRow.locator('input[type="checkbox"]'),
    ).not.toBeChecked();

    // 6. Toggle contest finalization on Day 2 and Day 1 for alice.
    const aliceRow = () =>
      page.locator('tbody tr', { hasText: 'alice' }).first();
    const finalizeBtn = aliceRow()
      .getByRole('button', { name: 'Finalize', exact: true })
      .first();
    await finalizeBtn.click();
    await expect(
      aliceRow().getByRole('button', { name: 'Unfinalize', exact: true }),
    ).toHaveCount(1);

    // Reload and verify finalization persisted, then unfinalize.
    await page.reload();
    await expect(
      aliceRow().getByRole('button', { name: 'Unfinalize', exact: true }),
    ).toHaveCount(1);
    await aliceRow()
      .getByRole('button', { name: 'Unfinalize', exact: true })
      .click();
    await expect(
      aliceRow().getByRole('button', { name: 'Unfinalize', exact: true }),
    ).toHaveCount(0);
  });
});
