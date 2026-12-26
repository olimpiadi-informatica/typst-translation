import { seedBasicContest } from '../helpers/api';
import { expect, loginAsAdmin, test } from '../helpers/fixtures';
import { buildTaskZip } from '../helpers/zip';

test.describe('Admin Tasks & AdminEditTaskPage', () => {
  test('create contest, import task ZIP, reject duplicate without update, update existing, and export translations', async ({
    page,
    api,
    allowConsoleError,
  }) => {
    allowConsoleError('status of 400');
    allowConsoleError('Failed to import file beta.zip');
    await api.loginAdmin();
    await loginAsAdmin(page);

    await page.getByRole('link', { name: 'Tasks' }).click();
    await expect(
      page.getByRole('heading', { name: 'Create Contest Day' }),
    ).toBeVisible();

    // Create a contest.
    const createCard = page.locator('.card', { hasText: 'Create Contest Day' });
    await createCard.getByPlaceholder('e.g. Day 1').fill('Practice Day');
    await createCard.getByRole('button', { name: 'Create' }).click();
    await expect(page.getByText('Created contest: Practice Day')).toBeVisible();
    await expect(
      page.getByRole('heading', { name: 'Contest: Practice Day' }),
    ).toBeVisible();

    // Import task ZIP.
    const importCard = page.locator('.card', { hasText: 'Import Task' });
    await importCard.locator('select').selectOption({ label: 'Practice Day' });
    const selectedContestId = await importCard.locator('select').inputValue();
    const zipV1 = buildTaskZip('beta', { includePng: true });
    await importCard.locator('input[type="file"]').setInputFiles({
      name: 'beta.zip',
      mimeType: 'application/zip',
      buffer: zipV1,
    });
    await importCard.getByRole('button', { name: 'Import' }).click();
    await expect(page.getByText('Imported file: beta.zip')).toBeVisible();
    await expect(page.locator('td', { hasText: 'beta' })).toBeVisible();
    // Refetch keeps the Import Task form mounted with the selected contest preserved.
    await expect(importCard.locator('select')).toHaveValue(selectedContestId);

    // Re-importing without "Update existing tasks" fails.
    await importCard.locator('input[type="file"]').setInputFiles({
      name: 'beta.zip',
      mimeType: 'application/zip',
      buffer: zipV1,
    });
    await importCard.getByRole('button', { name: 'Import' }).click();
    await expect(page.getByText(/Failed to import file beta\.zip/)).toBeVisible();

    // Checking "Update existing tasks" succeeds and creates a second version.
    await importCard.getByLabel('Update existing tasks').check();
    const zipV2 = buildTaskZip('beta', {
      statement:
        '#import "helper.typ": greeting\n\n= Task beta v2\n\n#greeting("Updated")\n',
      includePng: true,
    });
    await importCard.locator('input[type="file"]').setInputFiles({
      name: 'beta-v2.zip',
      mimeType: 'application/zip',
      buffer: zipV2,
    });
    await importCard.getByRole('button', { name: 'Import' }).click();
    await expect(page.getByText('Imported file: beta-v2.zip')).toBeVisible();

    // Verify export endpoint returns a valid ZIP (even when no translations yet).
    const all = await api.getAll();
    const contestId = all.contests.find(
      (c) => c.contest.name === 'Practice Day',
    )!.contest.id;
    const exportRes = await page.request.get(
      `/api/admin/export/translations/${contestId}`,
    );
    expect(exportRes.ok()).toBe(true);
    const exportBytes = await exportRes.body();
    // ZIP EOCD magic PK\x05\x06 (empty ZIP is 22 bytes starting with PK\x05\x06).
    expect(exportBytes.length).toBeGreaterThanOrEqual(22);
    expect(exportBytes.subarray(0, 2).toString('ascii')).toBe('PK');
  });

  test('AdminEditTaskPage compiles preview, shows diagnostics, switches files, and saves edits', async ({
    page,
    api,
  }) => {
    const seed = await seedBasicContest(api);
    await loginAsAdmin(page);

    await page.goto(`/admin/task/${seed.taskId}/edit`);
    await expect(
      page.getByRole('heading', { name: `Admin Edit: ${seed.taskName}` }),
    ).toBeVisible();

    // Wait for initial Typst compilation to produce a Blob SVG preview page.
    const previewImg = page
      .locator('.page-svg-container img[src^="blob:"]')
      .first();
    await expect(previewImg).toBeVisible({ timeout: 25_000 });
    await expect
      .poll(() =>
        previewImg.evaluate(
          (el: HTMLImageElement) => el.complete && el.naturalWidth > 0,
        ),
      )
      .toBe(true);
    await expect(page.getByText('1 page', { exact: true })).toBeVisible();
    await expect(page.getByText('Saved', { exact: true })).toBeVisible();

    // Switch to helper.typ and verify content loads.
    const fileSelect = page
      .locator('select')
      .filter({ has: page.locator('option', { hasText: 'statement.typ' }) });
    await fileSelect.selectOption({ label: 'alpha/statement/helper.typ' });

    const cmContent = page.locator('.cm-content').first();
    await expect(cmContent).toContainText('Hello from alpha');

    // Edit helper.typ via CodeMirror.
    await cmContent.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.type('\n// edited helper');
    await expect(page.getByText('Unsaved changes')).toBeVisible();

    // Switch to statement.typ, introduce syntax error, then fix it.
    await fileSelect.selectOption({ label: 'alpha/statement/statement.typ' });
    await expect(cmContent).toContainText('Task alpha');

    await cmContent.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.insertText('\n#unclosed(');
    await expect(page.locator('.badge-error', { hasText: 'Error' })).toBeVisible({
      timeout: 15_000,
    });
    // Last good preview stays visible while error badge is shown; Messages tab shows file path and clicking it focuses editor.
    await expect(previewImg).toBeVisible();
    await page.getByRole('button', { name: /Messages/ }).click();
    const diagCode = page
      .locator('code', { hasText: /alpha\/statement\/statement\.typ L\d+:C\d+/ })
      .first();
    await expect(diagCode).toBeVisible();
    await diagCode.click();
    await expect(cmContent).toBeFocused();

    // Fix syntax error and replace with valid Typst line.
    await page.keyboard.press('Control+z');
    await page.keyboard.type('\nEdited admin paragraph.');
    await expect(page.locator('.badge-error')).toHaveCount(0, {
      timeout: 15_000,
    });
    await expect(previewImg).toBeVisible();
    await expect
      .poll(() =>
        previewImg.evaluate(
          (el: HTMLImageElement) => el.complete && el.naturalWidth > 0,
        ),
      )
      .toBe(true);

    // Save all modified files via Ctrl+S even when focus is outside the editor.
    await page
      .getByRole('heading', { name: `Admin Edit: ${seed.taskName}` })
      .click();
    await page.keyboard.press('Control+s');
    await expect(page.getByText('Saved all modified files')).toBeVisible();
    await expect(page.getByText('Saved', { exact: true })).toBeVisible();

    // Reload and confirm both edited files persisted.
    await page.reload();
    await expect(
      page.locator('.page-svg-container img[src^="blob:"]').first(),
    ).toBeVisible({
      timeout: 25_000,
    });
    await expect(page.locator('.cm-content').first()).toContainText(
      'Edited admin paragraph.',
    );
    await fileSelect.selectOption({ label: 'alpha/statement/helper.typ' });
    await expect(page.locator('.cm-content').first()).toContainText(
      '// edited helper',
    );
  });
});
