import { expect, test } from '@playwright/test';
const sections = (page: import('@playwright/test').Page) => page.getByRole('navigation', { name: "Settings sections" });
test('screen text has its own shortcut and rejects a screenshot key', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const tabs = sections(page);
  await tabs.getByRole('button', { name: 'Screenshot', exact: true }).click();
  const screenshot = page.getByRole('button', { name: 'Keyboard shortcut', exact: true });
  const ocr = page.getByRole('button', { name: 'Copy text from screen (OCR)', exact: true });
  await expect(ocr).toHaveText('Off');
  await screenshot.click();
  await page.keyboard.press('F8');
  await expect(screenshot).toHaveText('F8');
  await ocr.click();
  await page.keyboard.press('F8');
  await expect(page.getByRole('alert')).toContainText('Choose a different shortcut for screen text');
  await expect(ocr).toHaveText('Off');
  await ocr.click();
  await page.keyboard.press('Control+Alt+T');
  await expect(ocr).toHaveText('Ctrl+Alt+T');
  await tabs.getByRole('button', { name: 'General', exact: true }).click();
  await tabs.getByRole('button', { name: 'Screenshot', exact: true }).click();
  await expect(ocr).toHaveText('Ctrl+Alt+T');
  await page.getByRole('button', { name: 'Turn off screen text shortcut' }).click();
  await expect(ocr).toHaveText('Off');
  await expect(screenshot).toHaveText('F8');
});

test('capture shortcut can be enabled, recorded and disabled', async ({ page }) => {
  await page.goto('/'); await page.getByRole('button', { name: "Settings", exact: true }).click();
  await sections(page).getByRole('button', { name: "Screenshot", exact: true }).click();
  // Each choice takes effect at once.
  const recorder = page.locator('.settings-section').getByRole('button', { name: "Keyboard shortcut", exact: true });
  await expect(recorder).toHaveText("Off");
  await recorder.click(); await expect(recorder).toHaveText('Press your key…'); await page.keyboard.press('PrintScreen');
  await expect(recorder).toHaveText('Print Screen');
  await recorder.click(); await page.keyboard.press('F8');
  await expect(recorder).toHaveText('F8');
  await page.getByRole('button', { name: "Turn off", exact: true }).click();
  await expect(recorder).toHaveText("Off");
  await expect(page.getByRole('button', { name: "Save settings" })).toHaveCount(0);
});

test('F12 explains the Windows restriction and F11 still works in both recorders', async ({ page }) => {
  await page.goto('/'); await page.getByRole('button', { name: "Settings", exact: true }).click();
  const recorder = page.locator('.settings-section').getByRole('button', { name: "Keyboard shortcut", exact: true });
  await recorder.click(); await page.keyboard.press('Control+Shift+F12');
  await expect(page.getByRole('alert')).toContainText('F12 is reserved by Windows');
  await page.keyboard.press('Control+Shift+F11');
  await expect(recorder).toHaveText('Ctrl+Shift+F11');
  await sections(page).getByRole('button', { name: 'Screenshot', exact: true }).click();
  await recorder.click(); await page.keyboard.press('Control+Shift+F12');
  await expect(page.getByRole('alert')).toContainText('F12 is reserved by Windows');
  await page.keyboard.press('Control+Alt+F11');
  await expect(recorder).toHaveText('Ctrl+Alt+F11');
  await sections(page).getByRole('button', { name: 'General', exact: true }).click();
  await expect(recorder).toHaveText('Ctrl+Shift+F11');
});
