import fs from 'node:fs';
import { seedBasicContest } from '../helpers/api';
import { expect, loginAsUser, test } from '../helpers/fixtures';

test.describe('Translation Editor, Typst Preview, Gemini, Reset & Compare', () => {
  test('acquire edit lock, edit & autosave, PDF download, Gemini mock, and Reset to ISC', async ({
    page,
    api,
  }) => {
    const seed = await seedBasicContest(api);
    await loginAsUser(page, seed.alice.username, seed.alice.password);

    await page.goto(`/task/${seed.taskId}/lang/${seed.alice.langId}`);
    await expect(
      page.getByRole('heading', { name: 'Task: alpha - Lang: IT' }),
    ).toBeVisible();

    // Starts read-only until Edit is clicked; preview compiles automatically.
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
    // Typst syntax highlighter emits styled spans inside CodeMirror lines.
    await expect(
      page.locator('.cm-content .cm-line span[class]').first(),
    ).toBeVisible();

    // Zoom controls update and reset zoom percentage.
    await expect(page.getByRole('button', { name: '100%' })).toBeVisible();
    await page.getByRole('button', { name: 'Zoom in' }).click();
    await expect(page.getByRole('button', { name: '125%' })).toBeVisible();
    await page.getByRole('button', { name: '125%' }).click();
    await expect(page.getByRole('button', { name: '100%' })).toBeVisible();

    // ISC reference tab shows the original ISC statement and switches back to Preview.
    await page.getByRole('button', { name: 'ISC', exact: true }).click();
    await expect(page.locator('#isc-reference-editor .cm-content')).toContainText(
      'First paragraph of alpha statement',
    );
    await page.getByRole('button', { name: 'Preview', exact: true }).click();
    await expect(previewImg).toBeVisible();

    // SyncTeX bidirectional jump: editor cursor -> preview highlight, and preview double-click -> editor focus + highlight.
    const statementEditor = page.locator('#statement-editor-editor .cm-content');
    await statementEditor.click();
    await page.getByRole('button', { name: 'Jump to cursor' }).click();
    await expect(page.locator('.sync-highlight')).toBeVisible();
    await expect(page.locator('.sync-highlight')).toHaveCount(0, {
      timeout: 5_000,
    });
    await page.locator('.page-svg-container').first().dblclick();
    await expect(page.locator('.sync-highlight')).toBeVisible();
    await expect(statementEditor).toBeFocused();

    // Acquire edit lock: untranslated statement starts unsaved and can be saved verbatim.
    await page.getByRole('button', { name: 'Edit', exact: true }).click();
    await expect(
      page.getByText('You can now edit this translation.'),
    ).toBeVisible();
    await expect(page.getByText('Not saved yet.', { exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.getByText('Saved', { exact: true })).toBeVisible();

    // Edit translation text and wait for throttled autosave to finish.
    const cmContent = page.locator('.cm-content').first();
    await cmContent.click();
    await page.keyboard.press('Control+End');
    const editSaved = page.waitForResponse(
      (res) =>
        res.url().endsWith('/api/update_translation') &&
        res.request().method() === 'POST' &&
        res.status() === 200,
    );
    await page.keyboard.type('\nTranslated Italian paragraph.');
    await editSaved;
    await expect(page.getByText('Saved', { exact: true })).toBeVisible({
      timeout: 15_000,
    });

    // Reloading preserves the edit lock (same tab session_token) and saved content.
    await page.reload();
    await expect(previewImg).toBeVisible({ timeout: 25_000 });
    await expect(page.getByText('Saved', { exact: true })).toBeVisible();
    await expect(page.locator('.cm-content').first()).toContainText(
      'Translated Italian paragraph.',
    );

    // PDF download emits a valid %PDF file.
    const [pdfDownload] = await Promise.all([
      page.waitForEvent('download'),
      page.getByRole('button', { name: /PDF/i }).click(),
    ]);
    expect(pdfDownload.suggestedFilename()).toBe('statement.pdf');
    const pdfPath = await pdfDownload.path();
    expect(pdfPath).not.toBeNull();
    const pdfBytes = fs.readFileSync(pdfPath!);
    expect(pdfBytes.subarray(0, 5).toString('ascii')).toBe('%PDF-');

    // Gemini dialog applies mocked translation to the editor.
    await page.route('**/api/get_ai_translation', async (route) => {
      await route.fulfill({
        status: 200,
        contentType: 'application/json',
        body: JSON.stringify(
          '= Task alpha (AI)\n\nMocked Gemini translation.\n',
        ),
      });
    });
    await page.getByRole('button', { name: 'Gemini' }).click();
    const geminiDialog = page.locator('dialog[open]');
    await expect(
      geminiDialog.getByRole('heading', { name: 'Translate with Gemini' }),
    ).toBeVisible();
    await geminiDialog.getByRole('button', { name: 'Translate' }).click();
    await expect(geminiDialog).toHaveCount(0);
    await expect(page.locator('.cm-content').first()).toContainText(
      'Mocked Gemini translation.',
    );
    await page.unroute('**/api/get_ai_translation');

    // Reset to ISC restores the original ISC text.
    await page.getByRole('button', { name: 'Reset to ISC' }).click();
    const resetDialog = page.locator('dialog[open]');
    await expect(
      resetDialog.getByRole('heading', {
        name: 'Reset statement to the ISC version',
      }),
    ).toBeVisible();
    await resetDialog.getByRole('button', { name: 'Reset' }).click();
    await expect(resetDialog).toHaveCount(0);
    await expect(page.locator('.cm-content').first()).toContainText(
      'First paragraph of alpha statement',
    );
    await expect(page.locator('.cm-content').first()).not.toContainText(
      'Mocked Gemini translation.',
    );
  });

  test('ISC read-only view and Compare ISC versions diff viewer', async ({
    page,
    api,
  }) => {
    const seed = await seedBasicContest(api);

    // Ensure distinct created_at timestamp for v2 on baseline statement_versions ordering.
    await new Promise((r) => setTimeout(r, 1100));

    // Admin updates task alpha to create v2.
    await api.importTask(
      seed.contestId,
      'alpha',
      {
        statement:
          '#import "helper.typ": greeting\n\n= Task alpha revised\n\n#greeting("Translator")\n\nUpdated ISC paragraph in v2.\n',
        includePng: true,
      },
      true,
    );

    await loginAsUser(page, seed.alice.username, seed.alice.password);

    // Open ISC read-only view (/task/:task).
    await page.goto(`/task/${seed.taskId}`);
    await expect(
      page.getByRole('heading', { name: 'Task: alpha - Lang: en_ISC' }),
    ).toBeVisible();
    await expect(
      page.locator('.page-svg-container img[src^="blob:"]').first(),
    ).toBeVisible({
      timeout: 25_000,
    });
    await expect(page.getByRole('button', { name: 'Edit' })).toHaveCount(0);

    // Select old ISC version and click Compare.
    const compareSelect = page.getByLabel('Compare ISC version');
    await expect(compareSelect).toBeVisible();
    const oldVersionValue = await compareSelect
      .locator('option')
      .nth(1)
      .getAttribute('value');
    expect(oldVersionValue).toBeTruthy();
    await compareSelect.selectOption(oldVersionValue!);
    await page.getByRole('button', { name: 'Compare' }).click();

    await expect(
      page.getByRole('heading', {
        name: 'Comparing ISC versions for task alpha',
      }),
    ).toBeVisible();
    await expect(page.locator('.cm-mergeView')).toBeVisible();
    await expect(page.locator('.cm-mergeView')).toContainText(
      'First paragraph of alpha statement',
    );
    await expect(page.locator('.cm-mergeView')).toContainText(
      'Updated ISC paragraph in v2.',
    );
  });

  test('lock-loss banner supports discarding remote conflicts and taking lock & saving', async ({
    page,
    context,
    api,
    allowConsoleError,
  }) => {
    allowConsoleError(/409/);
    allowConsoleError('Edit lock was taken by another tab.');
    const seed = await seedBasicContest(api);
    await loginAsUser(page, seed.alice.username, seed.alice.password);

    const editUrl = `/task/${seed.taskId}/lang/${seed.alice.langId}`;
    await page.goto(editUrl);
    await expect(page.getByText('Read-only', { exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Edit', exact: true }).click();
    await expect(page.getByText('Not saved yet.', { exact: true })).toBeVisible();

    const page2 = await context.newPage();
    try {
      await page2.goto(editUrl);
      await expect(page2.getByText('Read-only', { exact: true })).toBeVisible();
      await page2.getByRole('button', { name: 'Edit', exact: true }).click();
      await expect(
        page2.getByText('Not saved yet.', { exact: true }),
      ).toBeVisible();

      // Tab 2 saves a new version while holding the lock.
      const cm2 = page2.locator('#statement-editor-editor .cm-content');
      await cm2.click();
      await page2.keyboard.press('Control+End');
      const saveResponse = page2.waitForResponse(
        (res) =>
          res.url().endsWith('/api/update_translation') &&
          res.request().method() === 'POST' &&
          res.status() === 200,
      );
      await page2.keyboard.insertText(' TAB_TWO_SAVED');
      await expect(cm2).toContainText('TAB_TWO_SAVED');
      await saveResponse;
      await expect(page2.getByText('Saved', { exact: true })).toBeVisible({
        timeout: 15_000,
      });

      // Tab 1 edits atomically and hits 409 EditLockLost, preserving local edits.
      const cm1 = page.locator('#statement-editor-editor .cm-content');
      await cm1.click();
      await page.keyboard.press('Control+End');
      await page.keyboard.insertText(' TAB_ONE_DRAFT');

      const lockLostBanner = page.getByText(
        'Edit lock was taken by another tab. Your unsaved edits are still in the editor below.',
      );
      await expect(lockLostBanner).toBeVisible({ timeout: 15_000 });
      await expect(cm1).toContainText('TAB_ONE_DRAFT');

      // Recovery path 1: Discard & reload latest.
      await page
        .getByRole('button', { name: 'Discard & reload latest' })
        .click();
      await expect(lockLostBanner).toHaveCount(0);
      await expect(page.getByText('Read-only', { exact: true })).toBeVisible();
      await expect(cm1).toContainText('TAB_TWO_SAVED');
      await expect(cm1).not.toContainText('TAB_ONE_DRAFT');

      // Recovery path 2: Re-acquire lock in Tab 1, lose it to Tab 2 again, then Take lock & save.
      await page.getByRole('button', { name: 'Edit', exact: true }).click();
      await expect(page.getByText('Saved', { exact: true })).toBeVisible();

      await page2.reload();
      await expect(page2.getByText('Read-only', { exact: true })).toBeVisible();
      await page2.getByRole('button', { name: 'Edit', exact: true }).click();
      await expect(page2.getByText('Saved', { exact: true })).toBeVisible();

      await cm1.click();
      await page.keyboard.press('Control+End');
      await page.keyboard.insertText(' TAB_ONE_WINS');
      await expect(lockLostBanner).toBeVisible({ timeout: 15_000 });

      await page.getByRole('button', { name: 'Take lock & save' }).click();
      await expect(lockLostBanner).toHaveCount(0);
      await expect(page.getByText('Re-acquired edit lock.')).toBeVisible();
      await expect(page.getByText('Saved', { exact: true })).toBeVisible({
        timeout: 15_000,
      });

      await page.reload();
      await expect(page.getByText('Saved', { exact: true })).toBeVisible();
      await expect(cm1).toContainText('TAB_ONE_WINS');
    } finally {
      await page2.close();
    }
  });
});
