import { expect, test } from '@playwright/test';

for (const panel of [false, true]) test(`two selected images merge in selection order in the ${panel ? 'quick panel' : 'library'}`, async ({ page }) => {
  await page.addInitScript(panel => {
    const root = window as any;
    root.isTauri = true;
    root.__COPYLOOM_PANEL__ = panel;
    root.mergeRequests = [];
    let callback = 0;
    const image = { kind: 'image', content: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==', lastUsedAt: null, favorite: false, categoryIds: [] };
    const now = Date.now();
    const clips = [
      { ...image, id: 'newer', title: 'Newer screenshot', createdAt: now - 1000 },
      { ...image, id: 'older', title: 'Older screenshot', createdAt: now - 2000 },
      { ...image, kind: 'text', content: 'Note', id: 'note', title: 'Note', createdAt: now - 3000 },
    ];
    const meta = { categories: [], settings: { shortcut: 'Ctrl+Shift+V', retentionDays: null, theme: 'light' }, storage: 'encrypted', paused: false };
    root.__TAURI_INTERNALS__ = { transformCallback: () => ++callback, invoke: async (command: string, args: any) => {
      if (command === 'load_library') return { ...meta, revision: 1, clips };
      if (command.startsWith('plugin:event|')) return ++callback;
      if (command === 'merge_clip_images') {
        root.mergeRequests.push(args.ids);
        const merged = { ...image, id: 'merged', title: 'Merged image', customTitle: true, createdAt: now };
        return { id: merged.id, update: { ...meta, baseRevision: 1, revision: 2, upserted: [merged], removed: [] } };
      }
      return {};
    }};
    root.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  }, panel);
  await page.setViewportSize({ width: 820, height: 800 });
  await page.goto('/');
  const newer = page.getByRole('button', { name: 'Show Newer screenshot', exact: true });
  const older = page.getByRole('button', { name: 'Show Older screenshot', exact: true });
  if (panel) {
    await expect(newer).toHaveAttribute('aria-pressed', 'true');
    await older.click({ modifiers: ['Control'] });
    await older.click({ button: 'right' });
  } else {
    await older.click();
    await newer.click({ modifiers: ['Control'] });
    await newer.click({ button: 'right' });
  }
  await page.getByRole('menuitem', { name: 'Merge side by side' }).click();
  expect(await page.evaluate(() => (window as any).mergeRequests)).toEqual([panel ? ['newer', 'older'] : ['older', 'newer']]);
  await expect(page.getByRole('status').filter({ hasText: 'Merged image saved to history.' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Show Merged image', exact: true })).toBeFocused();
  await expect(older).toBeVisible();
  await expect(newer).toBeVisible();
  if (panel) return;
  await page.setViewportSize({ width: 1440, height: 900 });
  await older.click();
  await newer.click({ modifiers: ['Control'] });
  await expect(page.getByRole('button', { name: 'Merge side by side' })).toBeVisible();
  await older.click();
  await page.getByRole('button', { name: 'Show Note', exact: true }).click({ modifiers: ['Control'] });
  await expect(page.getByRole('button', { name: 'Merge side by side' })).toHaveCount(0);
});

test('the after-screenshot setting is saved and read back when switching views', async ({ page }) => {
  await page.goto('/'); await page.getByRole('button', { name: "Settings", exact: true }).click();
  await page.getByRole('navigation', { name: "Settings sections" }).getByRole('button', { name: "Screenshot", exact: true }).click();
  const mode = page.getByRole('combobox', { name: "After screenshot", exact: true }); await expect(mode).toHaveText("Copy to clipboard");
  await mode.click(); await page.getByRole('option', { name: "Open in editor", exact: true }).click();
  await expect(mode).toHaveText("Open in editor");
  await page.getByRole('navigation', { name: "Library", exact: true }).getByRole('button', { name: /^All clips/ }).click();
  await page.getByRole('button', { name: "Settings", exact: true }).click(); await page.getByRole('navigation', { name: "Settings sections" }).getByRole('button', { name: "Screenshot", exact: true }).click();
  await expect(mode).toHaveText("Open in editor");
});

for (const panel of [false, true]) test('Edit opens the image editor for images and the text dialog for text in the ' + (panel ? 'panel' : 'bibliotek'), async ({ page }) => {
  await page.addInitScript(panel => {
    const root = window as any; let callback = 0; root.isTauri = true; root.__COPYLOOM_PANEL__ = panel; root.editorRequests = []; root.saveRequests = [];
    const clips = ['image', 'text'].map((kind, index) => ({ id: 'test-' + index, title: kind === 'image' ? 'Testbild' : 'Testtext', kind, content: kind === 'image' ? 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==' : 'Hej', createdAt: Date.now(), lastUsedAt: null, favorite: false, categoryIds: [] }));
    root.__TAURI_INTERNALS__ = { transformCallback: () => ++callback, invoke: async (command: string, args: any) => {
      if (command === 'load_library') return { revision: 1, clips, categories: [], settings: { shortcut: 'Ctrl+Shift+V', retentionDays: null, theme: 'light' }, storage: 'encrypted', paused: false };
      if (command === 'open_editor') { root.editorRequests.push(args.id); return; }
      if (command === 'save_clip_image') { root.saveRequests.push(args); return 'C:\\Pictures\\' + args.name; }
      if (command.startsWith('plugin:event|')) return ++callback;
      return {};
    }}; root.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  }, panel);
  await page.goto('/'); await page.getByRole('button', { name: 'Show Testbild', exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: "Edit", exact: true }).click();
  expect(await page.evaluate(() => (window as any).editorRequests)).toEqual(['test-0']);
  // Save as exports the stored original under program and capture time; Copyloom when the program is unknown.
  await page.getByRole('button', { name: 'Show Testbild', exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: "Save as…", exact: true }).click();
  await expect.poll(() => page.evaluate(() => (window as any).saveRequests.length)).toBe(1);
  const request = await page.evaluate(() => (window as any).saveRequests[0]);
  expect(request.id).toBe('test-0'); expect(request.name).toMatch(/^Copyloom \d{4}-\d\d-\d\d \d{6}\.png$/);
  if (!panel) await expect(page.getByRole('status').filter({ hasText: 'Saved as ' + request.name })).toBeVisible();
  await page.getByRole('button', { name: 'Show Testtext', exact: true }).click({ button: 'right' }); await page.getByRole('menuitem', { name: "Edit", exact: true }).click();
  await expect(page.getByRole('dialog', { name: 'Edit text' })).toBeVisible();
  expect(await page.evaluate(() => (window as any).editorRequests)).toEqual(['test-0']);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Show Testtext', exact: true }).click({ button: 'right' });
  await expect(page.getByRole('menuitem', { name: "Save as…", exact: true })).toHaveCount(0);
});
