import fs from 'node:fs';
import { seedBasicContest } from '../helpers/api';
import { expect, loginAsStaff, test } from '../helpers/fixtures';

test.describe('Staff Printing page', () => {
  test('print queue updates with finalization, Printed checkbox persists, and PDF compilation downloads valid PDF', async ({
    page,
    api,
    allowConsoleError,
  }) => {
    const seed = await seedBasicContest(api);

    // Alice assigns IT to her contestant, saves translation, and finalizes Day 1.
    await api.logout();
    await api.loginUser(seed.alice.username, seed.alice.password);
    await api.assignLanguage(seed.alice.contestantId, seed.alice.langId);
    await api.saveTranslation(
      seed.taskId,
      seed.alice.langId,
      '#import "helper.typ": greeting\n\n= Task alpha (IT)\n\n#greeting("Stampa")\n',
    );
    await api.finalizeContest(seed.contestId);

    // Spy on window.open while delegating to the real implementation so we can inspect
    // the opened blob: PDF URL uniformly across Chromium (PDF viewer) and Firefox (PDF download).
    await page.addInitScript(() => {
      const w = window as unknown as { __openedUrls?: string[] };
      w.__openedUrls = [];
      const origOpen = window.open.bind(window);
      window.open = (...args: Parameters<typeof window.open>) => {
        if (typeof args[0] === 'string') {
          w.__openedUrls!.push(args[0]);
        }
        return origOpen(...args);
      };
    });

    await loginAsStaff(page);
    await expect(page.getByRole('heading', { name: 'Day 1' })).toBeVisible();

    // Print Queue shows 1 ready contestant (ITA-1).
    const printQueueCard = page.locator('.card', { hasText: 'Print Queue' });
    await expect(printQueueCard.locator('.badge-accent')).toHaveText('1');
    await expect(printQueueCard.getByText('ITA-1')).toBeVisible();

    const triggerPrintAndVerifyPdf = async (
      clickAction: () => Promise<void>,
    ) => {
      const beforeCount = await page.evaluate(
        () =>
          (window as unknown as { __openedUrls: string[] }).__openedUrls.length,
      );
      const popupWait = page
        .waitForEvent('popup', { timeout: 30_000 })
        .then((popup) => ({ kind: 'popup' as const, popup }));
      const downloadWait = page
        .waitForEvent('download', { timeout: 30_000 })
        .then((download) => ({ kind: 'download' as const, download }));
      popupWait.catch(() => {});
      downloadWait.catch(() => {});

      await clickAction();
      const outcome = await Promise.race([popupWait, downloadWait]);

      if (outcome.kind === 'popup') {
        await expect
          .poll(async () =>
            page.evaluate(
              () =>
                (window as unknown as { __openedUrls: string[] }).__openedUrls
                  .length,
            ),
          )
          .toBeGreaterThan(beforeCount);
        const blobUrl = await page.evaluate(
          () =>
            (window as unknown as { __openedUrls: string[] }).__openedUrls.at(
              -1,
            ) ?? '',
        );
        expect(blobUrl).toMatch(/^blob:/);
        const pdfHeader = await page.evaluate(async (url) => {
          const buf = new Uint8Array(await (await fetch(url)).arrayBuffer());
          return String.fromCharCode(...buf.slice(0, 5));
        }, blobUrl);
        expect(pdfHeader).toBe('%PDF-');
        if (!outcome.popup.isClosed()) {
          await outcome.popup.close();
        }
      } else {
        const pdfPath = await outcome.download.path();
        expect(pdfPath).not.toBeNull();
        expect(
          fs.readFileSync(pdfPath!).subarray(0, 5).toString('ascii'),
        ).toBe('%PDF-');
      }
    };

    // Print en_ISC generates a valid PDF in the Typst worker (including CJK font load).
    await triggerPrintAndVerifyPdf(() =>
      page.getByRole('button', { name: 'Print en_ISC', exact: true }).click(),
    );

    // Printing ITA-1 from Print Queue compiles translation PDF and marks contestant printed.
    await triggerPrintAndVerifyPdf(() =>
      printQueueCard.getByRole('button', { name: 'Print' }).first().click(),
    );

    // Queue drops to 0 and ITA-1's Printed checkbox is checked and persists across reload.
    await expect(printQueueCard.locator('.badge-accent')).toHaveText('0');
    const itaRow = page
      .locator('tbody tr', { hasText: 'ITA-1' })
      .filter({ has: page.locator('input[type="checkbox"]') })
      .first();
    await expect(itaRow.locator('input[type="checkbox"]')).toBeChecked();

    await page.reload();
    await expect(page.getByRole('heading', { name: 'Day 1' })).toBeVisible();
    await expect(printQueueCard.locator('.badge-accent')).toHaveText('0');
    await expect(itaRow.locator('input[type="checkbox"]')).toBeChecked();

    // Unchecking Printed puts ITA-1 back in the Print Queue and persists.
    await itaRow.locator('input[type="checkbox"]').uncheck();
    await expect(printQueueCard.locator('.badge-accent')).toHaveText('1');

    await page.reload();
    await expect(printQueueCard.locator('.badge-accent')).toHaveText('1');
    await expect(itaRow.locator('input[type="checkbox"]')).not.toBeChecked();

    // Failing print_status update disables the checkbox while in flight, then reverts cleanly.
    allowConsoleError(/status of 500|Failed to update print status/);
    let releaseFailure!: () => void;
    const failureGate = new Promise<void>((resolve) => {
      releaseFailure = resolve;
    });
    await page.route('**/api/admin/contest/contestant/print_status', async (route) => {
      await failureGate;
      await route.fulfill({
        status: 500,
        contentType: 'application/json',
        body: JSON.stringify({ InternalServerError: 'simulated failure' }),
      });
    });

    try {
      const checkbox = itaRow.locator('input[type="checkbox"]');
      await checkbox.click();
      await expect(checkbox).toBeDisabled();
      releaseFailure();
      await expect(page.getByText(/Failed to update print status/)).toBeVisible();
      await expect(checkbox).toBeEnabled();
      await expect(checkbox).not.toBeChecked();
    } finally {
      releaseFailure();
      await page.unroute('**/api/admin/contest/contestant/print_status');
    }
  });
});
