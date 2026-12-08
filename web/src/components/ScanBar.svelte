<script lang="ts">
  import Icon from './Icon.svelte';
  import ScanOptions from './ScanOptions.svelte';
  import { app, busy, cancelScan, preview, presetDefaults, scan, scannerReady } from '../lib/store.svelte';
  import { t, presetName } from '../lib/i18n.svelte';

  let { onOptions }: { onOptions: () => void } = $props();

  const ready = $derived(scannerReady());
  const working = $derived(busy());
  const scanning = $derived(app.job?.kind === 'scan' && (app.job.state === 'scanning' || app.job.state === 'processing'));
  const prog = $derived(scanning && app.job ? (app.job.state === 'scanning' ? app.job.progress : 1) : 0);
  const d = $derived(presetDefaults(app.preset));
</script>

<div class="bar">
  <div class="group left">
    <ScanOptions part="preset" />
    <ScanOptions part="color" />
  </div>

  <!-- mobile: one button opens the options sheet -->
  <button class="btn opts" onclick={onOptions} aria-label={t('scan.options')}>
    <Icon name="settings" size={16} />
    <span class="opts-text"><strong>{presetName(app.preset)}</strong><small>{d.dpi} dpi · {t(`color.${d.color}`)}</small></span>
  </button>

  <div class="shutter-wrap">
    {#if scanning}
      <button class="shutter busy" style:--p={prog} onclick={cancelScan} aria-label={t('common.cancel')} title={t('common.cancel') + ' (Esc)'}>
        <span class="ring"><span class="core"><Icon name="stop" size={24} stroke={2.2} /></span></span>
      </button>
      <span class="hint">{t('scan.cancelHint')}</span>
    {:else}
      <button class="shutter" disabled={!ready || working} onclick={scan} aria-label={t('scan.button')}>
        <span class="ring"><span class="core"><Icon name="scanner" size={26} stroke={2} /></span></span>
      </button>
      <span class="hint">{t('scan.button')} · <kbd>{t('key.space')}</kbd></span>
    {/if}
  </div>

  <div class="group right">
    <span class="dpi-wrap"><ScanOptions part="dpi" /></span>
    <button class="btn pv" onclick={() => preview()} disabled={!ready || working} title={t('scan.previewHint')}>
      <Icon name="eye" size={16} />{t('scan.preview')}<kbd>P</kbd>
    </button>
  </div>
</div>

<style>
  .bar {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 16px;
    padding: 14px 4px 2px;
  }
  .group { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .group.left { flex-direction: column; align-items: flex-start; gap: 8px; }
  .group.right { justify-content: flex-end; align-items: flex-start; flex-wrap: nowrap; }
  .opts { display: none; }
  .pv kbd { margin-left: 2px; font-size: 10px; padding: 0 4px; }
  .shutter-wrap { display: grid; justify-items: center; gap: 6px; }
  .shutter {
    --p: 0;
    width: 84px;
    height: 84px;
    border-radius: 50%;
    padding: 5px;
    background: conic-gradient(from 200deg, var(--accent-strong), var(--accent), #2aa7d6, var(--accent-strong));
    box-shadow: 0 8px 30px color-mix(in srgb, var(--accent) 35%, transparent);
    transition: transform 0.12s var(--ease), box-shadow 0.2s;
  }
  .shutter:hover:not(:disabled) { transform: scale(1.04); box-shadow: 0 10px 40px color-mix(in srgb, var(--accent) 50%, transparent); }
  .shutter:active:not(:disabled) { transform: scale(0.92); }
  .shutter:disabled { filter: grayscale(1); opacity: 0.4; box-shadow: none; }
  .shutter.busy {
    background: conic-gradient(var(--accent) calc(var(--p) * 360deg), var(--line-strong) 0);
    box-shadow: none;
  }
  .ring {
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    border-radius: 50%;
    background: var(--bg);
    padding: 4px;
  }
  .core {
    width: 100%;
    height: 100%;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--accent);
    color: var(--accent-ink);
  }
  .busy .core { background: var(--bg-elev-2); color: var(--danger); }
  .hint { font-size: 11px; color: var(--text-faint); letter-spacing: 0.02em; white-space: nowrap; }
  .hint kbd { font-size: 10px; padding: 0 4px; }

  @media (max-width: 1280px) {
    .group.right { flex-direction: column-reverse; align-items: flex-end; gap: 8px; }
  }
  @media (max-width: 1100px) {
    .bar { grid-template-columns: auto 1fr; }
    .shutter-wrap { grid-row: 1 / span 2; grid-column: 1; }
    .group.left { grid-column: 2; flex-direction: row; flex-wrap: wrap; }
    .group.right { grid-column: 2; flex-direction: row; justify-content: flex-start; flex-wrap: wrap; }
  }
  @media (max-width: 760px) {
    .bar { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 0 4px; }
    .group.left, .dpi-wrap { display: none; }
    .group.right { order: 3; }
    .opts { display: inline-flex; order: 1; height: 52px; padding: 0 12px; flex: 1; max-width: 150px; justify-content: flex-start; }
    .opts-text { display: grid; text-align: left; line-height: 1.2; min-width: 0; }
    .opts-text small { color: var(--text-dim); font-size: 11.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .shutter-wrap { order: 2; }
    .shutter { width: 68px; height: 68px; }
    .hint { display: none; }
    .pv { height: 52px; flex: 1; max-width: 150px; }
    .pv kbd { display: none; }
  }
</style>
