import { t, message, getLanguage } from '../i18n';
import { useConfirmation } from './ConfirmDialog';
import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, RotateCcw } from 'lucide-react';
import { DEFAULT_SETTINGS, clipsBefore, expiredClips, normalizeCaptureShortcut, normalizeShortcut, validateSettings } from '../domain/library';
import type { Action, CaptureVisibility, Library, Settings as AppSettings } from '../domain/library';
import { desktop, setCaptureRecording as suspendCaptureShortcut, subscribeRecordedShortcut, getWinV, setWinV, restartExplorer } from '../services/runtime';
import type { WinVStatus } from '../services/runtime';
import AutostartSettings from './AutostartSettings';
import type { StartMode } from './AutostartSettings';
import CaptureWarning from './CaptureWarning';
import { version } from '../../package.json';
import { getAutostart, setAutostart, getCaptureEnvironment, getUpdate, checkForUpdate, installUpdate, subscribeUpdate } from '../services/runtime';
import type { AutostartStatus, UpdateInfo } from '../services/runtime';
import Select from './Select';
import HistoryTransfer from './HistoryTransfer';
import ProgramExclusions from './ProgramExclusions';

const RETENTION = [1, 7, 30, 90, 365];
function retentionLabel(days: number | null): string {
  if (days === null) return t("Forever");
  if (days === 1) return t("1 day");
  if (days === 365) return t("1 year");
  return t('{count} days', { count: days });
}

function PercentControl({ id, value, min = 0, max = 100, disabled, onSave }: {
  id: string; value: number; min?: number; max?: number; disabled: boolean; onSave: (value: number) => Promise<boolean>;
}) {
  const input = useRef<HTMLInputElement>(null);
  const [draft, setDraft] = useState(value);
  const saveValue = useRef(onSave); saveValue.current = onSave;
  useEffect(() => {
    setDraft(value);
    const control = input.current!;
    const save = async () => { if (!await saveValue.current(control.valueAsNumber)) setDraft(value); };
    control.addEventListener('change', save);
    return () => control.removeEventListener('change', save);
  }, [value]);
  return <div className="percent-control">
    <input id={id} type="range" min={min} max={max} value={draft} aria-valuetext={`${draft}%`} ref={input}
      onChange={event => setDraft(event.currentTarget.valueAsNumber)} disabled={disabled} />
    <output aria-hidden="true">{draft}%</output>
  </div>;
}

/** Changes apply directly, except shorter retention and actions that delete history. */
export default function Settings({ library, act, deleteClips }: { library: Library; act: (action: Action) => Promise<boolean>; deleteClips: (ids: string[]) => Promise<boolean> }) {
  const { confirm, dialog } = useConfirmation();
  const settings = library.settings;
  const captureGuides = settings.captureGuides ?? (settings.captureMagnifier === 'holdCtrl' ? 'holdCtrl' : 'off');
  const colorInput = useRef<HTMLInputElement>(null);
  const magnifierScale = settings.magnifierScale ?? (settings.magnifierSize === 'small' ? 81 : settings.magnifierSize === 'large' ? 132 : 100);
  const selectionOpacity = settings.captureSelectionOpacity ?? (settings.captureSelectionColor === 'custom' ? 55 : 12);
  const captureVisibilityOptions = [
    { value: 'always', label: t("Always show") }, { value: 'holdCtrl', label: t("While holding Ctrl") }, { value: 'off', label: t("Off") },
  ];
  const [customRetention, setCustomRetention] = useState(settings.retentionDays !== null && !RETENTION.includes(settings.retentionDays));
  const [retentionDraft, setRetentionDraft] = useState(String(settings.retentionDays ?? 30));
  const [retentionBusy, setRetentionBusy] = useState(false);
  const [section, setSection] = useState<'general' | 'capture' | 'history'>('general');
  const [recording, setRecording] = useState<'panel' | 'capture' | 'ocr' | null>(null);
  const [recordingReady, setRecordingReady] = useState(!desktop);
  const recordingRef = useRef(recording); recordingRef.current = recording;
  const recordingQueue = useRef(Promise.resolve());
  const [error, setError] = useState('');
  const [autostart, setAutostartStatus] = useState<AutostartStatus | null>(null);
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [autostartError, setAutostartError] = useState('');
  const [reload, setReload] = useState(0);
  // Print Screen chosen while Windows still owns the key: kept here until Windows lets go.
  const [pendingCapture, setPendingCapture] = useState<string | null>(null);
  const [captureBusy, setCaptureBusy] = useState(false);
  const [winV, setWinVStatus] = useState<WinVStatus | null>(null);
  const [winVBusy, setWinVBusy] = useState(false);
  // 'current' after a check that found nothing newer; a found update replaces it.
  const [newVersion, setNewVersion] = useState<UpdateInfo | null>(null);
  const [updateState, setUpdateState] = useState<'idle' | 'checking' | 'current' | 'downloading'>('idle');
  const [updateError, setUpdateError] = useState('');
  useEffect(() => {
    if (!desktop) return;
    let off: (() => void) | null = null, disposed = false;
    void getUpdate().then(found => { if (!disposed && found) setNewVersion(found); }, () => {});
    void subscribeUpdate(setNewVersion).then(unlisten => { if (disposed) unlisten(); else off = unlisten; }, () => {});
    return () => { disposed = true; off?.(); };
  }, []);
  async function checkNow() {
    setUpdateState('checking'); setUpdateError('');
    try { const found = await checkForUpdate(); setNewVersion(found); setUpdateState(found ? 'idle' : 'current'); }
    catch (cause) { setUpdateError(String(cause)); setUpdateState('idle'); }
  }
  async function installNow() {
    setUpdateState('downloading'); setUpdateError('');
    try { await installUpdate(); }
    catch (cause) { setUpdateError(String(cause)); setUpdateState('idle'); }
  }
  useEffect(() => { if (desktop) void getWinV().then(setWinVStatus).catch(() => {}); }, [settings.winV]);
  useEffect(() => {
    if (!desktop) return;
    let active = true; setAutostartError('');
    void getAutostart().then(status => { if (active) setAutostartStatus(status); }).catch(() => { if (active) setAutostartError(t("Could not read the startup setting. Try again.")); });
    return () => { active = false; };
  }, [reload]);
  useEffect(() => {
    if (!recording) return;
    let active = true, off: (() => void) | undefined;
    setRecordingReady(false);
    recordingQueue.current = recordingQueue.current.then(async () => {
      if (!active) return;
      off = await subscribeRecordedShortcut(combo => {
        const target = recordingRef.current;
        if (active && target) void finishRecordingRef.current(target, combo);
      });
      if (!active) return;
      await suspendCaptureShortcut(true);
      if (active) setRecordingReady(true);
    }).catch(cause => { setError(String(cause)); setRecording(null); });
    const blur = () => setRecording(null);
    window.addEventListener('blur', blur);
    return () => {
      active = false;
      window.removeEventListener('blur', blur);
      recordingQueue.current = recordingQueue.current.then(async () => {
        off?.();
        await suspendCaptureShortcut(false);
      }).catch(cause => setError(String(cause)));
    };
  }, [!!recording]);

  async function apply(update: Partial<AppSettings>, expiry = false): Promise<boolean> {
    setError('');
    let next: AppSettings;
    try { next = validateSettings({ ...settings, ...update }); } catch (cause) { setError((cause as Error).message); return false; }
    const affected = expiry ? expiredClips(library, Date.now(), next.retentionDays, next.keepCategorized ?? false) : [];
    const shorter = next.retentionDays !== null && (settings.retentionDays === null || next.retentionDays < settings.retentionDays);
    if (expiry && (shorter || affected.length)) {
      const deletion = affected.length === 0 ? t("No clips will be deleted now.") : affected.length === 1 ? t("1 clip will be deleted now.") : t("{count} clips will be deleted now.", { count: affected.length });
      const description = [
        t("Clips older than {period} will be deleted automatically.", { period: retentionLabel(next.retentionDays) }),
        deletion,
        next.keepCategorized ? t("Favorites and clips in categories are kept.") : t("Favorites are kept."),
      ].join(' ');
      if (!await confirm({ title: t("Change how long clips are kept?"), description, confirmLabel: affected.length ? t("Change and delete") : t("Change retention"), destructive: affected.length > 0, dismissOnBackdrop: false })) return false;
    }
    if (!await act({ type: 'setSettings', settings: next })) return false;
    if (affected.length) await act({ type: 'prune', now: Date.now() });
    return true;
  }
  // Cleanup by date: everything created before the start of the chosen day, kept clips excepted.
  const [before, setBefore] = useState('');
  const cutoff = /^\d{4}-\d{2}-\d{2}$/.test(before) ? (([year, month, day]) => new Date(year, month - 1, day).getTime())(before.split('-').map(Number)) : null;
  const older = cutoff === null ? [] : clipsBefore(library, cutoff);
  const keptText = settings.keepCategorized ? t("Favorites and clips in categories are kept.") : t("Favorites are kept.");
  async function cleanUp() {
    if (cutoff === null || !older.length) return;
    const ids = older.map(clip => clip.id), images = older.some(clip => clip.kind === 'image');
    const date = new Intl.DateTimeFormat(getLanguage(), { day: 'numeric', month: 'long', year: 'numeric' }).format(cutoff);
    if (!await confirm({ title: ids.length === 1 ? t('Delete 1 clip created before {date}?', { date }) : t('Delete {count} clips created before {date}?', { count: ids.length, date }), description: [keptText, images ? '' : t("You can undo with Ctrl+Z.")].filter(Boolean).join(' ') })) return;
    if (await deleteClips(ids)) setBefore('');
  }
  const today = new Date(), todayValue = `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(2, '0')}-${String(today.getDate()).padStart(2, '0')}`;
  const latestApply = useRef(apply); latestApply.current = apply;
  useEffect(() => {
    const input = colorInput.current;
    if (!input) return;
    const save = () => void latestApply.current({ captureCustomColor: input.value });
    input.addEventListener('change', save);
    return () => input.removeEventListener('change', save);
  }, [section, settings.captureSelectionColor, settings.captureCustomColor]);
  const pendingRef = useRef(pendingCapture); pendingRef.current = pendingCapture;
  // Windows has released Print Screen (checked again on focus): use the key that was waiting for it.
  const blocked = useCallback((value: boolean) => {
    const key = pendingRef.current;
    if (!value && key) { setPendingCapture(null); void latestApply.current({ captureShortcut: key }); }
  }, []);
  async function chooseCapture(key: string | null) {
    setError('');
    if (desktop && key === 'PrintScreen') {
      try { if ((await getCaptureEnvironment()).printScreenEnabled) { setPendingCapture(key); return; } }
      catch { setError(t("Could not check the Windows setting. Try again.")); return; }
    }
    setCaptureBusy(true);
    try {
      setPendingCapture(null);
      await apply({ captureShortcut: key });
    } catch (cause) { setError(String(cause)); }
    finally { setCaptureBusy(false); }
  }
  async function chooseStart(mode: StartMode) {
    setAutostartBusy(true); setAutostartError('');
    try {
      if (mode === 'off') { if (autostart?.enabled) setAutostartStatus(await setAutostart(false)); return; }
      if (!autostart?.enabled || !autostart.currentExecutable) setAutostartStatus(await setAutostart(true));
      if (!!settings.startMinimized !== (mode === 'tray')) await apply({ startMinimized: mode === 'tray' });
    } catch (cause) { setAutostartError(t("Could not save the startup setting. ") + message(String(cause))); }
    finally { setAutostartBusy(false); }
  }
  // Windows reads the change only when Explorer starts again, so both directions offer that restart.
  async function chooseWinV(enabled: boolean, restartOnly = false) {
    setWinVBusy(true); setError('');
    try {
      if (!restartOnly) setWinVStatus(await setWinV(enabled));
      if (await confirm({ title: t("Restart File Explorer now?"), description: enabled ? t("Windows releases Win+V only when File Explorer restarts. Open folder windows close and the taskbar returns after a few seconds. You can also sign out and in later.") : t("Windows clipboard history gets Win+V back when File Explorer restarts. Open folder windows close. You can also sign out and in later."), confirmLabel: t("Restart"), destructive: false })) setWinVStatus(await restartExplorer());
    } catch (cause) { setError(String(cause)); }
    finally { setWinVBusy(false); }
  }
  // Win+V and the own shortcut are one choice: Win+V replaces it, any other shortcut gives Win+V back.
  const own = settings.shortcut.replace('Super', 'Win');
  const shortcutText = !desktop ? t("Works in this preview window. Global shortcuts are available in the Windows app.")
    : settings.winV ? (winV?.registered ? t("Win+V replaces Windows clipboard history. Choose another shortcut to give Win+V back to Windows.") : t("Windows still holds Win+V; until then {shortcut} works. Restart File Explorer, or sign out and in.", { shortcut: own }))
    : winV?.released ? t("Windows gets Win+V back when File Explorer restarts.")
    : t("In Remote Desktop, the shortcut may go to the remote computer.");
  async function chooseShortcut(shortcut: string) {
    if (!settings.winV) { await apply({ shortcut }); return; }
    // Leaving Win+V: Windows gets it back, then the new shortcut takes over.
    setWinVBusy(true);
    try { setWinVStatus(await setWinV(false)); } catch (cause) { setError(String(cause)); setWinVBusy(false); return; }
    setWinVBusy(false);
    // The settings in hand still say Win+V; say otherwise explicitly so it is not switched back on.
    if (await apply({ shortcut, winV: false })) await chooseWinV(false, true);
  }
  async function finishRecording(target: NonNullable<typeof recording>, combo: string) {
    if (recordingRef.current !== target) return;
    let shortcut: string;
    try { shortcut = target === 'panel' ? normalizeShortcut(combo) : normalizeCaptureShortcut(combo); }
    catch (cause) { setError((cause as Error).message); return; }
    recordingRef.current = null;
    setRecording(null);
    try {
      await recordingQueue.current;
      await suspendCaptureShortcut(false);
      if (target === 'panel') await chooseShortcut(shortcut);
      else if (target === 'capture') await chooseCapture(shortcut);
      else await apply({ ocrShortcut: shortcut });
    } catch (cause) { setError(String(cause)); }
  }
  const finishRecordingRef = useRef(finishRecording); finishRecordingRef.current = finishRecording;
  function record(target: NonNullable<typeof recording>, event: React.KeyboardEvent) {
    if (recording !== target) return;
    event.preventDefault(); event.stopPropagation();
    if (event.key === 'Escape') { setRecording(null); return; }
    if (!recordingReady) return;
    if (['Control', 'Alt', 'Shift', 'Meta'].includes(event.key)) return;
    const key = target !== 'panel' && event.key === 'PrintScreen' ? 'PrintScreen' : event.key.toUpperCase();
    const combo = [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.metaKey && 'Super', key].filter(Boolean).join('+');
    void finishRecording(target, combo);
  }
  const retention = settings.retentionDays;
  const retentionOptions = [...new Set([...RETENTION, ...(retention !== null ? [retention] : [])])].sort((a, b) => a - b).map(days => ({ value: String(days), label: retentionLabel(days) }));
  const draftDays = Number(retentionDraft);
  const validRetention = retentionDraft.trim() !== '' && Number.isInteger(draftDays) && draftDays >= 1 && draftDays <= 36500;
  async function chooseRetention(value: string) {
    if (value === 'custom') { setCustomRetention(true); setRetentionDraft(String(retention ?? 30)); return; }
    setRetentionBusy(true);
    try { if (await apply({ retentionDays: value === 'forever' ? null : Number(value) }, true)) setCustomRetention(false); }
    finally { setRetentionBusy(false); }
  }
  async function saveRetention() {
    if (!validRetention || retentionBusy || draftDays === retention) return;
    setRetentionBusy(true);
    try { await apply({ retentionDays: draftDays }, true); }
    finally { setRetentionBusy(false); }
  }
  const captureLabel = (key: string | null | undefined) => key === 'Shift+Super+S' ? 'Win+Shift+S' : key ? key.replace('PrintScreen', 'Print Screen').replace('Super', 'Win') : t("Off");

  return <div className="settings-content">{dialog}
    <div className="settings-topline"><nav className="settings-nav" aria-label={t("Settings sections")}>{([['general', t("General")], ['capture', t("Screenshot")], ['history', t("History")]] as const).map(([id, label]) => <button key={id} disabled={captureBusy} aria-current={section === id ? 'page' : undefined} onClick={() => { setRecording(null); setSection(id); }}>{label}</button>)}</nav><span className="settings-version">Copyloom {version}</span></div>
    {section === 'general' && <>
      <section className="settings-section"><h2>{t("Quick panel")}</h2>
        <div className="setting-row"><div><label id="shortcut-label">{t("Keyboard shortcut")}</label><p>{shortcutText}</p></div>
          <div className="shortcut-controls"><button className={`shortcut-recorder${recording === 'panel' ? ' recording' : ''}`} aria-labelledby="shortcut-label" disabled={winVBusy} onClick={() => setRecording('panel')} onBlur={() => setRecording(current => current === 'panel' ? null : current)} onKeyDown={event => record('panel', event)}>{recording === 'panel' ? recordingReady ? t("Press your shortcut…") : t("Working…") : settings.winV ? 'Win+V' : own}</button>
            {(settings.winV || settings.shortcut !== DEFAULT_SETTINGS.shortcut) && <button className="icon-button" title={t("Reset shortcut")} aria-label={t("Reset shortcut")} disabled={winVBusy} onClick={() => void chooseShortcut(DEFAULT_SETTINGS.shortcut)}><RotateCcw size={17} /></button>}
            {desktop && !settings.winV && <button className="text-button" disabled={winVBusy} onClick={() => void chooseWinV(true)}>Win+V</button>}
            {desktop && (settings.winV ? !winV?.registered : winV?.released) && <button className="text-button" disabled={winVBusy} onClick={() => void chooseWinV(!!settings.winV, true)}>{t("Restart File Explorer")}</button>}
          </div>
        </div>
        <div className="setting-row"><div><label htmlFor="panel-position">{t("Open at")}</label>{settings.panelPosition === 'caret' && <p>{t("Where an app shows no text cursor, the panel opens at the mouse pointer.")}</p>}</div>
          <Select id="panel-position" label={t("Open at")} value={settings.panelPosition ?? 'pointer'} onChange={value => void apply({ panelPosition: value as AppSettings['panelPosition'] })} options={[{ value: 'pointer', label: t("Mouse pointer") }, { value: 'caret', label: t("Text cursor") }, { value: 'center', label: t("Center of the screen") }, { value: 'last', label: t("Where it was last") }]} />
        </div>
        <div className="setting-row"><div><label htmlFor="panel-click">{t("Use a clip with")}</label><p>{t("Space previews the selected clip.")}</p></div>
          <Select id="panel-click" label={t("Use a clip with")} value={settings.panelClick ?? 'single'} onChange={value => void apply({ panelClick: value as AppSettings['panelClick'] })} options={[{ value: 'single', label: t("One click") }, { value: 'double', label: t("Double-click") }]} />
        </div>
        <div className="setting-row"><div><label htmlFor="panel-trash">{t("Trash button on rows")}</label><p>{t("Delete removes the selected clip without it too.")}</p></div>
          <Select id="panel-trash" label={t("Trash button on rows")} value={settings.panelTrash ?? 'always'} onChange={value => void apply({ panelTrash: value as AppSettings['panelTrash'] })} options={[{ value: 'always', label: t("Always shown") }, { value: 'hover', label: t("Shown on hover") }, { value: 'off', label: t("Hidden") }]} />
        </div>
        <div className="setting-row"><div><label htmlFor="paste-mode">{t("When you use a clip")}</label><p>{t("Hold Shift for plain text.")}</p></div>
          <Select id="paste-mode" label={t("When you use a clip")} value={settings.pasteDirectly === false ? 'clipboard' : 'direct'} onChange={value => void apply({ pasteDirectly: value === 'direct' })} options={[{ value: 'direct', label: t("Paste directly") }, { value: 'clipboard', label: t("Copy to clipboard") }]} />
        </div>
      </section>
      <section className="settings-section"><h2>{t("Startup")}</h2>
        <AutostartSettings status={autostart} minimized={!!settings.startMinimized} busy={autostartBusy} error={autostartError} onChange={mode => void chooseStart(mode)} onRepair={() => void chooseStart(settings.startMinimized ? 'tray' : 'library')} onRetry={() => setReload(value => value + 1)} />
      </section>
      <section className="settings-section"><h2>{t("Updates")}</h2>
        <div className="setting-row"><div><label htmlFor="check-updates">{t("Check for updates")}</label><p id="check-updates-help">{t("Once a day, on GitHub.")}</p></div>
          <label className="setting-switch"><input id="check-updates" role="switch" type="checkbox" aria-describedby="check-updates-help" disabled={!desktop} checked={settings.checkUpdates ?? true} onChange={event => void apply({ checkUpdates: event.target.checked })} /><span aria-hidden="true">{settings.checkUpdates ?? true ? t("On") : t("Off")}</span></label>
        </div>
        <div className="setting-row"><div><label>{t("New version")}</label><p>{!desktop ? t("Available in the Windows app.") : newVersion ? t('Copyloom {version} is available.', { version: newVersion.version }) : updateState === 'current' ? t("You have the latest version.") : t('You have Copyloom {version}.', { version })}</p></div>
          {newVersion ? <button className="text-button" disabled={updateState === 'downloading'} onClick={() => void installNow()}>{updateState === 'downloading' ? t("Downloading…") : t('Update to {version}', { version: newVersion.version })}</button>
            : <button className="text-button" disabled={!desktop || updateState === 'checking'} onClick={() => void checkNow()}>{updateState === 'checking' ? t("Checking…") : t("Check now")}</button>}
        </div>
        {updateError && <p className="inline-error" role="alert">{message(updateError)}</p>}
      </section>
      <section className="settings-section"><h2>{t("Appearance")}</h2>
        <div className="setting-row"><label htmlFor="theme">{t("Theme")}</label><Select id="theme" label={t("Theme")} value={settings.theme} onChange={value => void apply({ theme: value as AppSettings["theme"] })} options={[{ value: "system", label: t("Follow Windows") }, { value: "light", label: t("Light") }, { value: "dark", label: t("Dark") }]} /></div>
        <div className="setting-row"><label htmlFor="language">{t("Language")}</label><Select id="language" label={t("Language")} value={settings.language ?? 'en'} onChange={value => void apply({ language: value as 'en' | 'sv' })} options={[{ value: 'en', label: 'English' }, { value: 'sv', label: 'Svenska' }]} /></div>
      </section>
    </>}
    {section === 'capture' && <section className="settings-section"><h2>{t("Screenshot")}</h2>
      <div className="setting-row"><div><label id="capture-shortcut-label">{t("Keyboard shortcut")}</label><p>{t("Drag to select an area. Escape cancels.")}</p></div><div className="shortcut-controls">
        <button className={`shortcut-recorder${recording === 'capture' ? ' recording' : ''}`} aria-labelledby="capture-shortcut-label" disabled={captureBusy} onClick={() => setRecording('capture')} onBlur={() => setRecording(current => current === 'capture' ? null : current)} onKeyDown={event => record('capture', event)}>{captureBusy ? t("Working…") : recording === 'capture' ? recordingReady ? t("Press your key…") : t("Working…") : captureLabel(pendingCapture ?? settings.captureShortcut)}</button>
        {(pendingCapture ?? settings.captureShortcut) && <button className="text-button" disabled={captureBusy} onClick={() => void chooseCapture(null)}>{t("Turn off")}</button>}
      </div></div>
      {settings.captureShortcut === 'Shift+Super+S' && <p>{t("Win+Shift+S takes screenshots in Copyloom. Win+S and Win+V are unchanged.")}</p>}
      <CaptureWarning selected={pendingCapture ?? settings.captureShortcut ?? null} saved={settings.captureShortcut ?? null} recording={!!recording} onBlocked={blocked} />
      <div className="setting-row"><div><label id="ocr-shortcut-label">{t("Copy text from screen (OCR)")}</label><p>{t("Select an area to copy its text.")}</p></div><div className="shortcut-controls">
        <button className={`shortcut-recorder${recording === 'ocr' ? ' recording' : ''}`} aria-labelledby="ocr-shortcut-label" disabled={captureBusy} onClick={() => setRecording('ocr')} onBlur={() => setRecording(current => current === 'ocr' ? null : current)} onKeyDown={event => record('ocr', event)}>{recording === 'ocr' ? recordingReady ? t("Press your key…") : t("Working…") : captureLabel(settings.ocrShortcut)}</button>
        {settings.ocrShortcut && <button className="text-button" disabled={captureBusy} aria-label={t("Turn off screen text shortcut")} onClick={() => void apply({ ocrShortcut: null })}>{t("Turn off")}</button>}
      </div></div>
      <div className="setting-row"><label htmlFor="capture-magnifier">{t("Magnifier")}</label>
        <Select id="capture-magnifier" label={t("Magnifier")} disabled={captureBusy} value={settings.captureMagnifier ?? 'always'} onChange={value => void apply({ captureMagnifier: value as CaptureVisibility, captureGuides })} options={captureVisibilityOptions} />
      </div>
      <div className="setting-row"><label htmlFor="magnifier-size">{t("Magnifier size")}</label>
        <PercentControl id="magnifier-size" min={50} max={150} value={magnifierScale} disabled={captureBusy || settings.captureMagnifier === 'off'} onSave={value => apply({ magnifierScale: value })} />
      </div>
      <div className="setting-row"><label htmlFor="magnifier-shape">{t("Magnifier shape")}</label>
        <Select id="magnifier-shape" label={t("Magnifier shape")} disabled={captureBusy || settings.captureMagnifier === 'off'} value={settings.magnifierShape ?? 'round'} onChange={value => void apply({ magnifierShape: value as AppSettings['magnifierShape'] })} options={[
          { value: 'round', label: t("Round") }, { value: 'roundedRectangle', label: t("Rounded rectangle") },
        ]} />
      </div>
      <div className="setting-row"><label htmlFor="capture-guides">{t("Guide lines")}</label>
        <Select id="capture-guides" label={t("Guide lines")} disabled={captureBusy} value={captureGuides} onChange={value => void apply({ captureGuides: value as CaptureVisibility })} options={captureVisibilityOptions} />
      </div>
      <div className="setting-row"><label htmlFor="capture-selection-color">{t("Selection color")}</label>
        <Select id="capture-selection-color" label={t("Selection color")} disabled={captureBusy} value={settings.captureSelectionColor ?? 'blue'} onChange={value => void apply({ captureSelectionColor: value as AppSettings['captureSelectionColor'] })} options={[
          { value: 'blue', label: t("Blue") }, { value: 'green', label: t("Green") },
          { value: 'orange', label: t("Orange") }, { value: 'purple', label: t("Purple") },
          { value: 'custom', label: t("Custom color") },
        ]} />
      </div>
      {settings.captureSelectionColor === 'custom' && <div className="setting-row">
        <label htmlFor="capture-custom-color">{t("Custom color")}</label>
        <input id="capture-custom-color" className="capture-color-picker" type="color" ref={colorInput} key={settings.captureCustomColor} defaultValue={settings.captureCustomColor ?? '#00a9e6'} disabled={captureBusy} />
      </div>}
      <div className="setting-row"><label htmlFor="selection-opacity">{t("Selection opacity")}</label>
        <PercentControl id="selection-opacity" value={selectionOpacity} disabled={captureBusy} onSave={value => apply({ captureSelectionOpacity: value })} />
      </div>
      <div className="setting-row"><label htmlFor="capture-show-dimensions">{t("Show selection dimensions")}</label>
        <label className="setting-switch"><input id="capture-show-dimensions" role="switch" type="checkbox" checked={settings.captureShowDimensions ?? true} disabled={captureBusy} onChange={event => void apply({ captureShowDimensions: event.target.checked })} /><span aria-hidden="true">{settings.captureShowDimensions !== false ? t("On") : t("Off")}</span></label>
      </div>
      <div className="setting-row"><div><label htmlFor="after-capture">{t("After screenshot")}</label><p>{t("The original is always kept in the history.")}</p></div>
        <Select id="after-capture" label={t("After screenshot")} disabled={captureBusy} value={settings.captureBehavior ?? (settings.editAfterCapture ? 'edit' : 'copy')} onChange={value => void apply({ captureBehavior: value as 'copy' | 'edit' | 'choose', editAfterCapture: value === 'edit' })} options={[{ value: 'copy', label: t("Copy to clipboard") }, { value: 'edit', label: t("Open in editor") }, { value: 'choose', label: t("Show Copy / Edit menu") }]} />
      </div>
    </section>}
    {section === 'history' && <section className="settings-section"><h2>{t("History")}</h2>
      <div className="setting-row"><div><label htmlFor="retention">{t("Keep clips for")}</label><p>{t("Favorites stay until you delete them.")}</p></div>
        <div className="retention-controls"><Select id="retention" label={t("Keep clips for")} disabled={retentionBusy} value={customRetention ? 'custom' : retention === null ? 'forever' : String(retention)} onChange={value => void chooseRetention(value)} options={[...retentionOptions, { value: 'forever', label: retentionLabel(null) }, { value: 'custom', label: t("Custom") }]} />
          {customRetention && <form className="retention-custom" onSubmit={event => { event.preventDefault(); void saveRetention(); }}>
            <input type="number" aria-label={t("Number of days")} min={1} max={36500} step={1} required value={retentionDraft} disabled={retentionBusy} onChange={event => setRetentionDraft(event.target.value)} />
            <span>{t("days")}</span><button className="icon-button" type="submit" aria-label={t("Save")} title={t("Save")} disabled={retentionBusy || !validRetention || draftDays === retention}><Check size={17} /></button>
          </form>}
        </div>
      </div>
      <div className="setting-row"><div><label htmlFor="keep-categorized">{t("Keep clips in categories")}</label><p id="keep-categorized-help">{t("Clips in a category are not deleted automatically.")}</p></div>
        <label className="setting-switch"><input id="keep-categorized" role="switch" type="checkbox" aria-describedby="keep-categorized-help" checked={settings.keepCategorized ?? false} onChange={event => void apply({ keepCategorized: event.target.checked }, true)} /><span aria-hidden="true">{settings.keepCategorized ? t("On") : t("Off")}</span></label>
      </div>
      <div className="setting-row"><div><label htmlFor="clean-before">{t("Delete clips created before")}</label><p>{keptText}</p></div>
        <div className="setting-actions"><input id="clean-before" type="date" max={todayValue} value={before} onChange={event => setBefore(event.target.value)} />
          <button className="subtle-button danger" disabled={!older.length} onClick={() => void cleanUp()}>{cutoff === null ? t("Delete") : older.length === 1 ? t("Delete 1 clip") : t("Delete {count} clips", { count: older.length })}</button></div>
      </div>
      <ProgramExclusions programs={settings.excludedPrograms ?? []} onChange={excludedPrograms => apply({ excludedPrograms })} />
      {desktop && <HistoryTransfer library={library} />}
    </section>}
    {error && <p className="inline-error" role="alert">{message(error)}</p>}
  </div>;
}
