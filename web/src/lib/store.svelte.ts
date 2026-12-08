// Central reactive app state, fed by the REST API and the SSE event stream.
import { api, ApiError, type SettingsPatch } from './api';
import { t, presetName, actionName } from './i18n.svelte';
import { bbox, readingOrder } from './geometry';
import type {
  Area, ButtonAction, ColorMode, EventMap, ExportJob, Item, Preset, PreviewInfo, Project, ProjectSummary,
  Region, ScanJob, ScanRequest, Status,
} from './types';

export interface Toast {
  id: number;
  kind: 'info' | 'error' | 'success' | 'warning';
  text: string;
  icon?: string;
  action?: { label: string; run: () => void };
}

/** A region on the bed as the UI edits it (corners in scanner coordinates). */
export interface EditRegion extends Region {
  uid: number;
}

export type Theme = 'system' | 'dark' | 'light';

export const app = $state({
  status: null as Status | null,
  online: false, // SSE connection to the daemon
  projects: [] as ProjectSummary[],
  project: null as Project | null, // the active project, with items
  preset: 'photos' as Preset, // follows the active project's preset
  preview: null as PreviewInfo | null,
  regions: [] as EditRegion[],
  selRegion: null as number | null, // uid of the selected region on the bed
  scanned: false, // the regions on the bed were scanned since the last preview
  job: null as ScanJob | null,
  jobStarted: 0, // performance.now() when this client first saw app.job
  // first sample with rows coming in (progress > 0): the measured rate starts here, so the
  // scanner's warm-up (≈ 5 s at 0 % on the LiDE 400) and a restore mid-way do not skew it
  jobRate: null as { t: number; p: number } | null,
  exports: {} as Record<string, ExportJob>,
  selected: [] as string[], // selected item ids (multi-select)
  toasts: [] as Toast[],
  learning: false, // settings: waiting for a hardware button press
  lastButton: null as { button: number; at: number } | null,
  theme: (localStorage.getItem('platen.theme') as Theme | null) ?? 'system',
});

// ---------- toasts ----------

let toastSeq = 0;
export function toast(text: string, kind: Toast['kind'] = 'info', ms = 3500, action?: Toast['action'], icon?: string) {
  const id = ++toastSeq;
  app.toasts.push({ id, kind, text, action, icon });
  if (app.toasts.length > 4) app.toasts.shift();
  setTimeout(() => dismiss(id), ms);
}
export function dismiss(id: number) {
  app.toasts = app.toasts.filter((x) => x.id !== id);
}

export function fail(e: unknown) {
  const msg = e instanceof ApiError ? (e.status === 0 ? t('error.network') : e.message) : String(e);
  if (e instanceof ApiError && e.status === 409) toast(t('error.busy'), 'warning', 3000);
  else toast(t('error.generic', { msg }), 'error', 5000);
}

// ---------- theme ----------

export function applyTheme() {
  const el = document.documentElement;
  if (app.theme === 'system') el.removeAttribute('data-theme');
  else el.dataset.theme = app.theme;
  const dark = app.theme === 'dark' || (app.theme === 'system' && !matchMedia('(prefers-color-scheme: light)').matches);
  document.querySelector('meta[name=theme-color]')?.setAttribute('content', dark ? '#0d0f13' : '#f3f4f7');
}
export function setTheme(th: Theme) {
  app.theme = th;
  localStorage.setItem('platen.theme', th);
  applyTheme();
}

// ---------- derived helpers ----------

export const flip = () => app.status?.settings.orientation === 180;
export const bedMm = (): [number, number] => app.status?.scanner.bed_mm ?? [216, 297];
export const scannerReady = () => app.online && !!app.status?.scanner.connected;
export const busy = () =>
  !!app.status?.scanner.busy || (!!app.job && (app.job.state === 'scanning' || app.job.state === 'processing'));
export function presetDefaults(p: Preset = app.preset) {
  return app.status?.settings.presets[p] ?? { dpi: p === 'photos' ? 600 : 300, color: 'color' as ColorMode };
}

// ---------- loading ----------

export async function loadProjects() {
  app.projects = await api.projects();
}

export async function loadActiveProject() {
  const id = app.status?.active_project ?? null;
  if (!id) {
    app.project = null;
    app.selected = [];
    return;
  }
  const p = await api.project(id);
  // Ignore a stale response if the active project changed while loading.
  if ((app.status?.active_project ?? null) !== id) return;
  if (app.project?.id !== id) {
    app.selected = [];
    app.preset = p.preset;
  } else {
    app.selected = app.selected.filter((s) => p.items.some((x) => x.id === s));
  }
  app.project = p;
}

/** Reload the active project after a failed optimistic update. */
export function rollback(e: unknown) {
  fail(e);
  loadActiveProject().catch(fail);
}

let firstLoad = true;
async function refreshAll() {
  try {
    const st = await api.status();
    app.status = st;
    syncJob(st.job ?? null, true);
    await Promise.all([loadProjects(), loadActiveProject()]);
    if (firstLoad) {
      firstLoad = false;
      restoreLearn();
      await initialPreview();
    }
  } catch (e) {
    fail(e);
  }
}

/** The daemon replays its latest preview right after the first `status` event of a stream. */
let previewEventSeen = false;

/**
 * Auto-preview on page load only when the daemon has no preview yet. Every visitor used to start
 * a 12 s scan; now an existing preview (replayed over SSE) is simply shown.
 */
async function initialPreview() {
  // the replay normally arrives long before the REST calls above return; allow a short grace period
  for (let i = 0; i < 8 && !previewEventSeen; i++) await new Promise((r) => setTimeout(r, 100));
  const st = app.status;
  if (previewEventSeen || app.preview || !st?.scanner.connected || !st.settings.auto_preview) return;
  if (st.scanner.busy || st.job || app.job) return;
  await preview(true);
}

// ---------- settings ----------

let saveTimer: ReturnType<typeof setTimeout> | undefined;
let pending: SettingsPatch = {};
/** Optimistic, debounced settings change (merged patches, one PUT). */
export function saveSettings(patch: SettingsPatch) {
  const st = app.status;
  if (!st) return;
  const presets = patch.presets ? { ...st.settings.presets, ...patch.presets } : st.settings.presets;
  st.settings = { ...st.settings, ...patch, presets } as Status['settings'];
  pending = {
    ...pending,
    ...patch,
    ...(patch.presets ? { presets: { ...pending.presets, ...patch.presets } } : {}),
    ...(patch.buttons ? { buttons: { ...pending.buttons, ...patch.buttons } } : {}),
  };
  clearTimeout(saveTimer);
  saveTimer = setTimeout(async () => {
    const body = pending;
    pending = {};
    try {
      app.status = await api.saveSettings(body);
    } catch (e) {
      rollbackStatus(e);
    }
  }, 300);
}

function rollbackStatus(e: unknown) {
  fail(e);
  api.status().then((s) => (app.status = s), fail);
}

/** Change dpi / color of the current preset (they are the preset's defaults, shared with the buttons). */
export function setPresetOption(patch: Partial<{ dpi: number; color: ColorMode }>) {
  const p = app.preset;
  saveSettings({ presets: { [p]: { ...presetDefaults(p), ...patch } } });
}

export async function setPreset(p: Preset) {
  app.preset = p;
  app.selRegion = null;
  const proj = app.project;
  if (!proj || proj.preset === p) return;
  proj.preset = p;
  try {
    await api.updateProject(proj.id, { preset: p });
  } catch (e) {
    rollback(e);
  }
}

// ---------- projects ----------

export async function selectProject(id: string | null) {
  try {
    app.status = await api.setActive(id);
    await loadActiveProject();
  } catch (e) {
    fail(e);
  }
}

export function defaultProjectName() {
  const d = new Date();
  return t('projects.defaultName', {
    date: d.toLocaleDateString(undefined, { day: '2-digit', month: '2-digit' }) +
      ' ' + d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }),
  });
}

export async function createProject(name: string): Promise<Project | null> {
  try {
    const p = await api.createProject(name, app.preset);
    // POST /api/projects does not activate the project: make it the active (button) target.
    app.status = await api.setActive(p.id);
    app.project = p;
    app.selected = [];
    await loadProjects();
    return p;
  } catch (e) {
    fail(e);
    return null;
  }
}

// ---------- scanning ----------

export async function preview(quiet = false) {
  if (!scannerReady()) return;
  try {
    const j = await api.preview();
    ownJobs.add(j.job);
    trackJob(j);
  } catch (e) {
    if (!(quiet && e instanceof ApiError && e.status === 409)) fail(e);
  }
}

const strip = (r: EditRegion): Region => ({ kind: r.kind, corners: r.corners, angle: r.angle, confidence: r.confidence });

/** Build the scan request for the current preset from the regions on the bed. */
export function scanRequest(): ScanRequest | 'no-photos' {
  const preset = app.preset;
  const { dpi, color } = presetDefaults(preset);
  const body: ScanRequest = { preset, dpi, color };
  if (preset === 'photos') {
    const photos = app.regions.filter((r) => r.kind === 'photo');
    if (!photos.length) return 'no-photos';
    body.regions = readingOrder(photos, flip()).map(strip);
  } else if (preset === 'document') {
    const doc = app.regions.find((r) => r.kind === 'document');
    // Explicit: the user may have deleted the detected document region (→ whole bed).
    if (app.preview) body.area = doc ? bbox([doc.corners]) : [0, 0, 1, 1];
  }
  return body;
}

/** The area the next scan covers (for the estimate), fractions of the bed. */
export function scanArea(): Area {
  const r = scanRequest();
  if (r === 'no-photos') return [0, 0, 1, 1];
  if (r.regions) {
    const [x0, y0, x1, y1] = bbox(r.regions.map((x) => x.corners));
    const mx = 3 / bedMm()[0], my = 3 / bedMm()[1]; // the daemon adds a 3 mm margin
    return [Math.max(0, x0 - mx), Math.max(0, y0 - my), Math.min(1, x1 + mx), Math.min(1, y1 + my)];
  }
  return r.area ?? [0, 0, 1, 1];
}

export async function scan() {
  if (!scannerReady() || busy()) return;
  const body = scanRequest();
  if (body === 'no-photos') {
    toast(app.preview ? t('scan.noPhotos') : t('scan.needPreview'), 'warning', 6000, {
      label: t('scan.preview'),
      run: () => preview(),
    });
    return;
  }
  let proj = app.project;
  if (!proj) proj = await createProject(defaultProjectName());
  if (!proj) return;
  try {
    const j = await api.scan(proj.id, body);
    ownJobs.add(j.job);
    trackJob(j);
  } catch (e) {
    fail(e);
  }
}

export async function cancelScan() {
  try {
    await api.cancel();
  } catch (e) {
    fail(e);
  }
}

/** Jobs started by this client (a finished scan of ours triggers the auto-preview, not others'). */
const ownJobs = new Set<string>();

let jobClear: ReturnType<typeof setTimeout> | undefined;
function trackJob(j: ScanJob) {
  clearTimeout(jobClear);
  if (app.job?.job !== j.job) {
    app.jobStarted = performance.now();
    app.jobRate = null;
  }
  if (!app.jobRate && j.state === 'scanning' && j.progress > 0) app.jobRate = { t: performance.now(), p: j.progress };
  app.job = j;
  if (j.state === 'done' || j.state === 'error' || j.state === 'cancelled') {
    // keep the finished live image a moment so it does not flicker away
    jobClear = setTimeout(() => {
      if (app.job?.job === j.job) app.job = null;
    }, j.kind === 'scan' && j.state === 'done' ? 1200 : 300);
  }
}

const active = (j: ScanJob | null | undefined) => !!j && (j.state === 'scanning' || j.state === 'processing');

/**
 * Adopt the daemon's view of the running job (`status.job`): after a reload or reconnect the
 * scan display comes back. Job events stay authoritative for a job we already follow.
 * `resync`: the status is a fresh full state, so a job we still show as running has ended.
 */
function syncJob(j: ScanJob | null, resync: boolean) {
  if (j && active(j)) {
    if (app.job?.job !== j.job || resync) trackJob(j);
  } else if (resync && active(app.job)) {
    app.job = null;
  }
}

// ---------- regions ----------

let uidSeq = 0;
export const newUid = () => ++uidSeq;

export function regionsChanged() {
  app.scanned = false;
}

// ---------- items ----------

export function upsertItem(item: Item, index?: number) {
  const p = app.project;
  if (!p) return;
  const i = p.items.findIndex((x) => x.id === item.id);
  if (i >= 0) p.items[i] = item;
  else if (index !== undefined && index >= 0 && index <= p.items.length) p.items.splice(index, 0, item);
  else p.items.push(item);
}

export function removeItemLocal(project: string, item: string) {
  app.selected = app.selected.filter((x) => x !== item);
  if (app.project?.id === project) app.project.items = app.project.items.filter((x) => x.id !== item);
}

/** Optimistic delete of several items; reloads the project if the daemon refuses. */
export async function deleteItems(ids: string[]) {
  const p = app.project;
  if (!p || !ids.length) return;
  for (const id of ids) removeItemLocal(p.id, id);
  try {
    for (const id of ids) await api.deleteItem(p.id, id);
    toast(ids.length === 1 ? t('items.deleted') : t('items.deletedN', { n: ids.length }), 'info', 1800);
  } catch (e) {
    rollback(e);
  }
}

export async function patchItem(item: Item, patch: Parameters<typeof api.updateItem>[2]) {
  const p = app.project;
  if (!p) return;
  const projId = p.id;
  Object.assign(item, patch, { state: 'processing' });
  try {
    const n = await api.updateItem(projId, item.id, patch);
    if (app.project?.id === projId) upsertItem(n);
  } catch (e) {
    rollback(e);
  }
}

export async function reprocess(item: Item) {
  const p = app.project;
  if (!p) return;
  item.state = 'processing';
  try {
    upsertItem(await api.reprocess(p.id, item.id));
  } catch (e) {
    rollback(e);
  }
}

// ---------- hardware buttons: learn mode ----------

let learnSaved: Record<string, ButtonAction> | null = null;

/**
 * Wait for hardware button presses. The daemon sends a `button` event for every press, also for
 * buttons mapped to "none"; so only buttons with an action are switched to "none" meanwhile
 * (nothing scans), and only those are put back afterwards. With nothing mapped, nothing is written.
 */
export function startLearning() {
  const st = app.status;
  if (!st || app.learning) return;
  learnSaved = {};
  for (let i = 1; i <= st.scanner.buttons; i++) learnSaved[String(i)] = st.settings.buttons[String(i)] ?? 'none';
  const mapped = Object.entries(learnSaved).filter(([, a]) => a !== 'none');
  if (mapped.length) {
    // if the page dies while learning, the next load restores the mapping (see restoreLearn)
    localStorage.setItem('platen.learnRestore', JSON.stringify(Object.fromEntries(mapped)));
    saveSettings({ buttons: Object.fromEntries(mapped.map(([n]) => [n, 'none' as ButtonAction])) });
  }
  app.learning = true;
  app.lastButton = null;
}

/** The mapping to write back after learning: what was mapped before, plus changes made meanwhile. */
function learnRestore(): Record<string, ButtonAction> {
  const cur = app.status?.settings.buttons ?? {};
  const out: Record<string, ButtonAction> = {};
  for (const [n, a] of Object.entries(learnSaved ?? {})) if (a !== 'none' || (cur[n] ?? 'none') !== 'none') out[n] = a;
  return out;
}

export function stopLearning() {
  if (!app.learning) return;
  app.learning = false;
  const back = learnRestore();
  if (Object.keys(back).length) saveSettings({ buttons: back });
  learnSaved = null;
  localStorage.removeItem('platen.learnRestore');
}

/** A previous page was closed while learning: put its button mapping back. */
function restoreLearn() {
  const raw = localStorage.getItem('platen.learnRestore');
  if (!raw) return;
  localStorage.removeItem('platen.learnRestore');
  try {
    const b = JSON.parse(raw);
    if (b && typeof b === 'object') saveSettings({ buttons: b });
  } catch { /* corrupt */ }
}

/** Change one button's action (also while learning: it is what gets restored afterwards). */
export function setButtonAction(n: string, a: ButtonAction) {
  if (app.learning && learnSaved) {
    learnSaved[n] = a;
    if (app.status) app.status.settings.buttons = { ...app.status.settings.buttons };
    return;
  }
  saveSettings({ buttons: { [n]: a } });
}
export function buttonAction(n: string): ButtonAction {
  return (app.learning && learnSaved ? learnSaved[n] : app.status?.settings.buttons[n]) ?? 'none';
}

// Leaving the page while learning must not leave the buttons disabled.
addEventListener('pagehide', () => {
  if (!app.learning || !learnSaved) return;
  const back = learnRestore();
  if (Object.keys(back).length) void api.saveSettings({ buttons: back }, true).catch(() => {});
});

// ---------- events ----------

let es: EventSource | null = null;
let wasOnline = false;
let retryMs = 1000;
let retryTimer: ReturnType<typeof setTimeout> | undefined;

function on<K extends keyof EventMap>(name: K, fn: (d: EventMap[K]) => void) {
  es!.addEventListener(name, (ev) => {
    // The native EventSource 'error' event carries no data; only named server events do.
    if (!(ev instanceof MessageEvent) || ev.data == null) return;
    try {
      fn(JSON.parse(ev.data));
    } catch (err) {
      console.warn('bad event', name, err);
    }
  });
}

// Every (re)connect refetches the full state, so missed events are resynced via refreshAll().
export function connect() {
  clearTimeout(retryTimer);
  es?.close();
  es = new EventSource('/api/events');

  es.onopen = () => {
    app.online = true;
    retryMs = 1000;
    if (wasOnline) toast(t('error.reconnected'), 'success', 2000);
    wasOnline = true;
    void refreshAll();
  };
  es.onerror = () => {
    if (app.online) toast(t('error.network'), 'error', 4000);
    app.online = false;
    if (es?.readyState === EventSource.CLOSED) {
      clearTimeout(retryTimer);
      retryTimer = setTimeout(connect, retryMs);
      retryMs = Math.min(retryMs * 2, 30000);
    }
  };

  on('status', (s) => {
    const prevActive = app.status?.active_project;
    const prevButtons = app.status?.settings.buttons;
    app.status = s;
    // keep the local mapping while learning (the daemon has all buttons on "none")
    if (app.learning && prevButtons) s.settings.buttons = prevButtons;
    if (s.active_project !== prevActive) void loadActiveProject();
    if (s.job !== undefined) syncJob(s.job, false);
  });

  on('job', (j) => {
    const prev = app.job;
    trackJob(j);
    if (j.kind === 'scan' && j.state === 'done' && prev?.state !== 'done') {
      app.scanned = true;
      // only the client that started the scan previews the next batch (not every open tab)
      if (ownJobs.has(j.job) && app.status?.settings.auto_preview) setTimeout(() => preview(true), 400);
    }
    if (j.state === 'done' || j.state === 'error' || j.state === 'cancelled') ownJobs.delete(j.job);
    if (j.state === 'error' && prev?.state !== 'error') toast(t('scan.failed', { msg: j.error ?? '' }), 'error', 6000);
  });

  on('preview', (d) => {
    previewEventSeen = true;
    // A replay on (re)connect of the preview we already show: keep the user's edited regions.
    if (app.preview && d.image === app.preview.image) {
      app.preview = d;
      return;
    }
    const hadPreview = !!app.preview;
    // fresh = a preview job ran while we watched; a replay after a page load must not nag
    const fresh = app.job?.kind === 'preview';
    app.preview = d;
    app.regions = readingOrder(d.regions, flip()).map((r) => ({ ...r, uid: newUid() }));
    app.selRegion = null;
    app.scanned = false;
    if (!fresh) return;
    // Suggest the preset matching what the worker found.
    const want: Preset | null = d.layout === 'document' ? 'document' : d.layout === 'photos' ? 'photos' : null;
    if (want && want !== app.preset && (hadPreview || app.project?.items.length)) {
      toast(t(want === 'document' ? 'preview.looksDocument' : 'preview.looksPhotos'), 'info', 8000, {
        label: t('preview.switchTo', { preset: presetName(want) }),
        run: () => setPreset(want),
      });
    } else if (want && want !== app.preset) {
      void setPreset(want);
    }
  });

  on('item', (d) => {
    if (d.project === app.project?.id) upsertItem(d.item, d.index);
    const s = app.projects.find((x) => x.id === d.project);
    if (s) s.item_count++;
  });

  on('item_updated', (d) => {
    if (d.project === app.project?.id) upsertItem(d.item);
    if (d.item.state === 'error') toast(`${t('items.error')}: ${d.item.error ?? ''}`, 'error', 5000);
  });

  on('item_deleted', (d) => {
    removeItemLocal(d.project, d.item);
    const s = app.projects.find((x) => x.id === d.project);
    if (s) s.item_count = Math.max(0, s.item_count - 1);
  });

  on('project', (p) => {
    const i = app.projects.findIndex((x) => x.id === p.id);
    if (i >= 0) app.projects[i] = p;
    else app.projects.unshift(p);
    if (app.project?.id === p.id) {
      app.project.name = p.name;
      if (app.project.preset !== p.preset) app.preset = app.project.preset = p.preset;
      if (p.item_count !== app.project.items.length) void loadActiveProject();
    }
  });

  on('project_deleted', (d) => {
    app.projects = app.projects.filter((x) => x.id !== d.id);
    if (app.project?.id === d.id) app.project = null;
  });

  on('button', (d) => {
    app.lastButton = { button: d.button, at: performance.now() };
    if (app.learning) return; // the settings drawer shows which row it was
    const what = d.action === 'none' ? t('button.noAction') : actionName(d.action);
    const name = app.status?.scanner.button_labels?.[String(d.button)];
    toast(t('button.pressed', { n: name ? `${d.button} (${name})` : d.button, action: what }), 'info', 4000, undefined, 'button');
  });

  on('export', (j) => {
    app.exports[j.job] = j;
  });

  on('error', (d) => {
    if (typeof d?.message === 'string') toast(d.message, 'error', 5000);
  });
}
