# Changelog

## 0.1.48 – 2026-12-16

- Faster startup: the history loads without reading and decrypting every stored image. With 300 MB of images in a test history, loading went from 1.2 s to 34 ms. The first start after the update rebuilds the history once (a few seconds); clips copied meanwhile are not saved.
- Start with Windows uses a Task Scheduler logon task instead of the Run key, so Copyloom no longer waits behind other startup apps. An existing autostart moves over automatically; the Run key is used where the task is not allowed.
- Uninstalling removes the autostart.

## 0.1.47 – 2026-12-03

- Fixed Shift+S incorrectly starting a screenshot when Win+Shift+S is selected and a Windows-key release event was missed. Screenshot detection and shortcut recording now check the current modifier state instead of relying on cached key events.
- Screen text has its own configurable shortcut, separate from the screenshot shortcut.
- Shortcut recording explains that Windows reserves F12 instead of saving a shortcut that cannot be activated.

## 0.1.46 – 2026-11-30

- Hold Delete in the clip list to remove successive clips. Use Shift with the Up or Down arrow to select a range and delete it with one confirmation.
- The selection opacity slider reaches the left edge at 0% and the right edge at 100%. The magnifier size slider also uses the full track.

## 0.1.45 – 2026-11-30

- Screen capture reuses the magnifier's outline and samples each magnified pixel once, reducing redraw work as you move the mouse.
- Area selection has a thin outline that turns white over dark areas and gray over light areas. It remains visible at 0% selection opacity.

## 0.1.44 – 2026-11-30

- Adjust the magnifier size from 50% to 150%. Its smooth outline adapts to the background, and the image inside stays pixel-sharp.
- A small plus marks the pointer, with a gap in the guide lines around it. Set selection opacity anywhere from 0% to 100%.
- Selection dimensions have tighter labels. Turn off *Show selection dimensions* under Settings → Screenshot to hide them.
- The Print Screen notice opens the Windows Settings page that contains the toggle and gives its buttons more room.

## 0.1.43 – 2026-11-30

- Both magnifier shapes now have a dark gray outline.
- Screenshot guide lines remain one pixel wide and blend softly with the background.

## 0.1.42 – 2026-11-30

- **Merge images side by side:** select two images in the library or quick panel and choose *Merge side by side*. The first image you select goes on the left. The result is saved as a new image in history, and both originals stay in place.
- **Screenshot magnifier and guide lines:** under Settings → Screenshot, set each to *Always show*, *While holding Ctrl*, or *Off*. The magnifier sits closer to the pointer and has three sizes and two shapes, round and rounded rectangle. The one-pixel guide lines and the magnifier center on the same pixel as the pointer.
- **Screenshot selection:** choose a preset or pick your own tint under *Selection color*. The selection border is gone, and the dimensions use lighter-weight text on compact dark backgrounds.

## 0.1.41 – 2026-11-12

- **Win+Shift+S for screenshots:** click the shortcut box under Settings → Screenshot and press Win+Shift+S. Copyloom takes only that exact combination; Win+S for Windows search and Win+V keep working. No registry change and no File Explorer restart. Choose another shortcut or turn it off, and Windows gets its snipping shortcut back at once.
- The shortcut box now records keys Windows normally takes first, such as Win+Shift+S and Print Screen, even while Copyloom has focus. The separate Print Screen and Win+Shift+S preset buttons are gone; the box is enough.
- These keys are handled by a small hidden helper (`copyloom.exe --keyboard-helper`), because Windows does not let a WebView2 window's own process see keyboard input while that window has focus. It runs only when needed and exits with Copyloom.
- Fixed: Settings could freeze when screenshot or Win+V status was read while a shortcut was changing.
- Fixed: a shortcut could not be saved if *After screenshot* had never been chosen.

## 0.1.40 – 2026-11-10

- **Library:** the Quick panel and Add buttons are removed from the top bar. Sorting and expand/collapse all days now sit directly above the dates. The quick panel and its shortcut remain available.
- **Image editor:** move and resize the selected pixelation while Pixelate is active, without creating another effect. Pixelation stays visible while drawing, moving and resizing instead of temporarily becoming an outline. Undo and redo still work.
- Resize handles use standard directional cursors: diagonal at corners and horizontal or vertical at edges. Movable shapes show a move cursor, and panning shows a hand. Handles also work while the shape's drawing tool remains active.
- **History:** choose *Custom* retention, enter 1 to 36,500 whole days and save. Shorter retention always asks for confirmation, even when no clips will be deleted now, for both presets and custom days. The dialog shows the selected period, immediate deletion count and protected clips. Clicking outside leaves it open; Cancel or Escape keeps the history and setting. Longer retention and Forever apply directly. Favorites remain protected.
- **Confirmations:** clearer separation from the background, especially in dark mode, with a lighter dialog surface, larger readable body text, deeper shadow and stronger background dimming. This also applies to the editor's unsaved-changes dialog.
- **Updates:** Copyloom looks for a new version on GitHub shortly after it starts and then once a day. When one is out, the library says so, and one click installs it and starts the new version. Nothing installs without that click.
- Settings → General → *Updates*: turn the daily check off, or check now.
- The installer is verified against Copyloom's own signing key before it runs.
- Versions up to 0.1.39 cannot update themselves; install 0.1.40 once by hand.

## 0.1.39 – 2026-10-20

- **Delete a day:** right-click a day heading in the library and choose *Delete day*. It removes the clips under that heading in the current view, favorites included, after a confirmation that says how many.
- **Clean up by date:** Settings → History → *Delete clips created before* removes everything older than the chosen date. Favorites are kept, and so are clips in categories when *Keep clips in categories* is on.
- Day headings and row times now switch language at once, roll over at midnight, and keep their “13 min” times current.

## 0.1.38 – 2026-10-14

First public source release.

- **Quick panel:** a compact list that opens at the mouse pointer, the text cursor, the centre of the screen, or where it was last.
  - Search as you type, and filter by favorites or category.
  - Space previews a clip, and a trash button removes one.
  - It can be moved and resized; size and position are remembered.
  - A click or a double-click pastes, as you choose in Settings.
- **Library:** clips grouped by day, with the selected clip shown in full. Favorites, categories, renaming, text editing, and copying several texts together.
- **Images:**
  - Capture an area of the screen with a key of your choice.
  - An editor with arrows, rectangles, text, highlighting, numbered steps, pixelation, redaction and cropping.
  - Text recognition with Windows' built-in engine.
- **History:**
  - Encrypted storage (SQLCipher, key protected with the Windows account) in a folder you choose.
  - Retention from a day to forever, and app exclusions.
  - Local backups, and password-protected export and restore.
- **Win+V:** can open the quick panel instead of Windows' clipboard history, and can be given back.
- **Interface:** English and Swedish, light and dark.
