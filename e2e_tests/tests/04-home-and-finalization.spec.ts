import { seedBasicContest } from '../helpers/api';
import { expect, loginAsUser, test } from '../helpers/fixtures';

test.describe('HomePage, contestant languages, public sharing & finalization', () => {
  test('assigning contestant languages, sharing public language across users, and finalizing contest', async ({
    browser,
    server,
    page,
    api,
    allowConsoleError,
  }) => {
    const seed = await seedBasicContest(api);

    // Bob logs in and marks FR public so Alice can choose it.
    const bobCtx = await browser.newContext({
      baseURL: server.baseUrl,
      ignoreHTTPSErrors: true,
    });
    const bobPage = await bobCtx.newPage();
    try {
      await loginAsUser(bobPage, seed.bob.username, seed.bob.password);
      const bobPublicCheckbox = bobPage
        .locator('.card', { hasText: 'Languages' })
        .locator('input[type="checkbox"]')
        .first();
      await expect(bobPublicCheckbox).not.toBeChecked();
      await bobPublicCheckbox.check();
      await expect(
        bobPage.getByText('Language public status updated successfully'),
      ).toBeVisible();

      // Alice logs in: initially Finalize is blocked by undecided contestant ITA-1.
      await loginAsUser(page, seed.alice.username, seed.alice.password);
      const contestCard = () =>
        page.locator('.card', { hasText: 'Contest: Day 1' });
      const finalizeButton = () =>
        contestCard().getByRole('button', { name: 'Finalize', exact: true });

      await expect(finalizeButton()).toBeDisabled();
      await expect(
        contestCard().getByText(/choose a language for contestants: ITA-1/),
      ).toBeVisible();

      // Alice sees Bob's public FR language in the dropdown, selects her own IT language.
      const langSelect = page.getByLabel('Contestant language').first();
      await expect(langSelect.locator('option', { hasText: 'FR' })).toHaveCount(
        1,
      );
      await langSelect.selectOption(String(seed.alice.langId));
      await expect(
        page.getByText('Contestant language updated successfully'),
      ).toBeVisible();

      // Now blocker switches from undecided contestant to missing translation for alpha in IT.
      await expect(finalizeButton()).toBeDisabled();
      await expect(
        contestCard().getByText(/missing translations for Task 'alpha' in 'IT'/),
      ).toBeVisible();

      // Reload confirms language assignment persisted.
      await page.reload();
      await expect(page.getByLabel('Contestant language').first()).toHaveValue(
        String(seed.alice.langId),
      );

      // Save translation for alpha in IT via Alice's API context (editor flow is covered in 05-editor).
      const aliceApiCtx = await page.context().request;
      await aliceApiCtx.post('/api/user/set_translation_session_token', {
        data: {
          task_id: seed.taskId,
          language_id: seed.alice.langId,
          session_token: 'finalize-test-token',
        },
      });
      await aliceApiCtx.post('/api/update_translation', {
        data: {
          task_id: seed.taskId,
          language_id: seed.alice.langId,
          content: Array.from(
            Buffer.from('= Task alpha (IT)\n\nTraduzione italiana.\n', 'utf8'),
          ),
          session_token: 'finalize-test-token',
        },
      });

      await page.reload();
      await expect(finalizeButton()).toBeEnabled();

      // Finalize via confirmation modal.
      await finalizeButton().click();
      const dialog = page.locator('dialog[open]');
      await expect(
        dialog.getByRole('heading', { name: /Finalize contest Day 1/ }),
      ).toBeVisible();
      await dialog.getByRole('button', { name: 'Confirm' }).click();
      await expect(page.getByText('Contest finalized!')).toBeVisible();

      await expect(
        contestCard().getByRole('button', { name: 'Finalized', exact: true }),
      ).toBeDisabled();
      // Edit link turns into View link once finalized.
      await expect(
        contestCard().getByRole('link', { name: 'Edit' }),
      ).toHaveCount(0);
      await expect(
        contestCard().getByRole('link', { name: 'View' }),
      ).toHaveCount(2);

      // Post-finalization UI rollbacks: select and untranslated Public checkbox revert cleanly on 400.
      allowConsoleError(
        /status of 400|Failed to update contestant language|Failed to update language public status/,
      );
      await page.getByLabel('Contestant language').first().selectOption('');
      await expect(
        page.getByText(/Failed to update contestant language/),
      ).toBeVisible();
      await expect(page.getByLabel('Contestant language').first()).toHaveValue(
        String(seed.alice.langId),
      );

      await api.addUserLanguage(seed.alice.id, 'DE');
      await page.reload();
      const dePublicCheckbox = page
        .locator('.card', { hasText: 'Languages' })
        .locator('tr', { hasText: 'DE' })
        .locator('input[type="checkbox"]');
      await expect(dePublicCheckbox).not.toBeChecked();
      await dePublicCheckbox.click();
      await expect(
        page.getByText(/Failed to update language public status/),
      ).toBeVisible();
      await expect(dePublicCheckbox).not.toBeChecked();

      // Post-finalization backend invariants: contestant language changes and re-finalization are rejected.
      const assignAfterFinal = await aliceApiCtx.post(
        '/api/user/assign_language_to_contestant',
        {
          data: {
            contestant_id: seed.alice.contestantId,
            language_id: null,
          },
        },
      );
      expect(assignAfterFinal.status()).toBe(400);

      const refinalize = await aliceApiCtx.post(
        '/api/user/finalize_translation',
        {
          headers: { 'content-type': 'application/json' },
          data: JSON.stringify(seed.contestId),
        },
      );
      expect(refinalize.status()).toBe(400);
      expect(await refinalize.text()).toContain('already finalized');

      const aiAfterFinal = await aliceApiCtx.post('/api/get_ai_translation', {
        data: {
          task_id: seed.taskId,
          prompt: 'Translate to Italian',
          model: 'Gemini35FlashLite',
        },
      });
      expect(aiAfterFinal.status()).toBe(400);
      expect(await aiAfterFinal.text()).toContain('finalized');
    } finally {
      await bobCtx.close();
    }
  });
});
