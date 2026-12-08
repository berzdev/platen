<script lang="ts">
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import { app, fail } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';
  import { api, ApiError } from '../lib/api';
  import type { ExportRequest } from '../lib/types';

  let { onClose }: { onClose: () => void } = $props();

  const proj = $derived(app.project);
  const worker = $derived(app.status?.worker);
  const ocrAvailable = $derived(!!worker?.ocr);
  const languages = $derived(worker?.ocr_languages?.length ? worker.ocr_languages : ['deu', 'eng']);

  // Scope: the selection (if any) or the whole project, in project order.
  const selCount = $derived(app.selected.length);
  let scope = $state<'all' | 'selection'>(app.selected.length ? 'selection' : 'all');
  const ids = $derived(
    scope === 'selection' && proj ? proj.items.filter((x) => app.selected.includes(x.id)).map((x) => x.id) : null,
  );
  const count = $derived(ids ? ids.length : (proj?.items.length ?? 0));
  const onlyDocs = $derived(!!proj?.items.length && proj.items.every((x) => x.kind === 'document'));

  let format = $state<'pdf' | 'zip'>(localStorage.getItem('platen.exportFormat') === 'zip' ? 'zip' : 'pdf');
  let ocr = $state(localStorage.getItem('platen.ocr') !== 'off');
  let langs = $state<string[]>(savedLangs());
  let raw = $state(false);
  let jobId = $state<string | null>(null);
  let downloaded = false;

  const job = $derived(jobId ? app.exports[jobId] : null);

  const langNames: Record<string, string> = {
    deu: 'Deutsch', eng: 'English', fra: 'Français', spa: 'Español', ita: 'Italiano', nld: 'Nederlands',
    pol: 'Polski', por: 'Português', ces: 'Čeština', dan: 'Dansk', swe: 'Svenska', fin: 'Suomi',
    rus: 'Русский', tur: 'Türkçe', lat: 'Latina', frk: 'Fraktur', osd: 'OSD',
  };

  function savedLangs(): string[] {
    try {
      const v = JSON.parse(localStorage.getItem('platen.langs') ?? '');
      if (Array.isArray(v)) return v.filter((x) => typeof x === 'string');
    } catch { /* missing or corrupt */ }
    return ['deu', 'eng'];
  }

  function toggleLang(l: string) {
    langs = langs.includes(l) ? langs.filter((x) => x !== l) : [...langs, l];
  }

  async function start() {
    if (!proj) return;
    localStorage.setItem('platen.ocr', ocr ? 'on' : 'off');
    localStorage.setItem('platen.langs', JSON.stringify(langs));
    localStorage.setItem('platen.exportFormat', format);
    downloaded = false;
    try {
      const body: ExportRequest =
        format === 'pdf'
          ? { format, ocr: ocrAvailable && ocr, languages: langs.filter((l) => languages.includes(l)) }
          : { format, raw };
      if (ids) body.items = ids;
      const r = await api.exportProject(proj.id, body);
      jobId = r.job;
      app.exports[r.job] ??= { job: r.job, project: proj.id, state: 'running', progress: 0, download: null, error: null };
    } catch (e) {
      fail(e);
    }
  }

  // SSE is the fast path; poll as well so a missed event can't leave the job hanging.
  const running = $derived(job?.state === 'running');
  $effect(() => {
    const id = jobId;
    if (!id || !running) return;
    const timer = setInterval(async () => {
      try {
        app.exports[id] = await api.exportJob(id);
      } catch (e) {
        const j = app.exports[id];
        if (e instanceof ApiError && e.status === 404 && j) app.exports[id] = { ...j, state: 'error', error: e.message };
      }
    }, 2000);
    return () => clearInterval(timer);
  });

  // Auto-download once when done.
  $effect(() => {
    if (job?.state === 'done' && job.download && !downloaded) {
      downloaded = true;
      const a = document.createElement('a');
      a.href = job.download;
      a.download = '';
      document.body.appendChild(a);
      a.click();
      a.remove();
    }
  });
</script>

<Modal title={t('export.title')} {onClose} width="520px">
  <div class="content">
    {#if !proj || !proj.items.length}
      <p class="muted">{t('export.noItems')}</p>
    {:else}
      {#if selCount}
        <div class="seg wide" role="radiogroup" aria-label={t('export.scope')}>
          <button role="radio" aria-checked={scope === 'all'} class:on={scope === 'all'} onclick={() => (scope = 'all')}>{t('export.all', { n: proj.items.length })}</button>
          <button role="radio" aria-checked={scope === 'selection'} class:on={scope === 'selection'} onclick={() => (scope = 'selection')}>{t('export.selection', { n: selCount })}</button>
        </div>
      {/if}
      <div class="choices">
        <button class="choice" class:on={format === 'pdf'} onclick={() => (format = 'pdf')} disabled={running}>
          <span class="ic"><Icon name="file" size={22} /></span>
          <span><strong>{t('export.pdf')}</strong><small>{onlyDocs ? t('export.pdfHintDocs') : t('export.pdfHint')}</small></span>
        </button>
        <button class="choice" class:on={format === 'zip'} onclick={() => (format = 'zip')} disabled={running}>
          <span class="ic"><Icon name="photos" size={22} /></span>
          <span><strong>{t('export.zip')}</strong><small>{t('export.zipHint')}</small></span>
        </button>
      </div>

      {#if format === 'pdf'}
        <label class="row" class:disabled={!ocrAvailable}>
          <button class="switch" class:on={ocr && ocrAvailable} disabled={!ocrAvailable} onclick={() => (ocr = !ocr)} aria-label={t('export.ocr')} aria-pressed={ocr && ocrAvailable}></button>
          <span>
            {t('export.ocr')}
            <small class="faint">{ocrAvailable ? t('export.ocrHint') : t('export.ocrUnavailable')}</small>
          </span>
        </label>
        {#if ocrAvailable && ocr}
          <div class="langs">
            <span class="label muted">{t('export.languages')}</span>
            <div class="chips">
              {#each languages as l}
                <button class="chip" class:on={langs.includes(l)} aria-pressed={langs.includes(l)} onclick={() => toggleLang(l)}>{langNames[l] ?? l}</button>
              {/each}
            </div>
          </div>
        {/if}
      {:else}
        <label class="row">
          <button class="switch" class:on={raw} onclick={() => (raw = !raw)} aria-label={t('export.raw')} aria-pressed={raw}></button>
          <span>{t('export.raw')}<small class="faint">{t('export.rawHint')}</small></span>
        </label>
      {/if}

      {#if job}
        <div class="progress" class:err={job.state === 'error'} class:done={job.state === 'done'} role="status">
          <div class="track"><div class="fill" style:width="{Math.round((job.state === 'done' ? 1 : job.progress) * 100)}%"></div></div>
          <div class="pstate">
            {#if job.state === 'running'}
              <span>{t('export.running')}</span><span class="mono">{Math.round(job.progress * 100)}%</span>
            {:else if job.state === 'done'}
              <span class="ok"><Icon name="check" size={15} />{t('export.done')}</span>
              {#if job.download}<a class="btn sm" href={job.download} download><Icon name="download" size={14} />{t('export.download')}</a>{/if}
            {:else}
              <span>{t('export.failed')}: {job.error}</span>
            {/if}
          </div>
        </div>
      {/if}

      <div class="actions">
        <button class="btn ghost" onclick={onClose}>{t('common.close')}</button>
        <button class="btn primary" onclick={start} disabled={running || !count}>
          <Icon name="download" size={16} />
          {t(format === 'pdf' ? 'export.startPdf' : 'export.startZip', { n: count })}
        </button>
      </div>
    {/if}
  </div>
</Modal>

<style>
  .content { padding: 18px 20px 20px; display: grid; gap: 16px; }
  .seg.wide { width: 100%; }
  .seg.wide button { flex: 1; justify-content: center; }
  .choices { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  .choice {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px;
    text-align: left;
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: var(--bg-elev-2);
    transition: border-color 0.15s, background 0.15s;
  }
  .choice:hover:not(:disabled) { border-color: var(--line-strong); }
  .choice.on { border-color: var(--accent); background: var(--accent-soft); }
  .choice small, .row small { display: block; color: var(--text-dim); font-size: 12px; margin-top: 2px; }
  .ic { width: 40px; height: 40px; border-radius: 10px; display: grid; place-items: center; background: var(--bg-hover); flex: none; }
  .choice.on .ic { background: var(--accent); color: var(--accent-ink); }
  .row { display: flex; align-items: center; gap: 12px; cursor: pointer; }
  .row.disabled { cursor: default; opacity: 0.7; }
  .langs { display: grid; gap: 8px; }
  .label { font-size: 12px; }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .chip { height: 28px; padding: 0 12px; border-radius: 14px; border: 1px solid var(--line); background: var(--bg-elev-2); font-size: 13px; color: var(--text-dim); }
  .chip.on { border-color: var(--accent); color: var(--text); background: var(--accent-soft); }
  .progress { display: grid; gap: 8px; }
  .track { height: 8px; border-radius: 4px; background: var(--bg-hover); overflow: hidden; }
  .fill { height: 100%; background: var(--accent); border-radius: 4px; transition: width 0.3s var(--ease); }
  .progress.done .fill { background: var(--ok); }
  .progress.err .fill { background: var(--danger); }
  .pstate { display: flex; align-items: center; justify-content: space-between; font-size: 13px; color: var(--text-dim); min-height: 30px; }
  .progress.err .pstate { color: var(--danger); }
  .ok { display: inline-flex; align-items: center; gap: 6px; color: var(--ok); font-weight: 600; }
  .actions { display: flex; justify-content: flex-end; gap: 8px; padding-top: 4px; }
  @media (max-width: 480px) { .choices { grid-template-columns: 1fr; } }
</style>
