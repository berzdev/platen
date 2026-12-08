<script lang="ts">
  // The scan controls, usable piece by piece (desktop bar) or stacked (mobile sheet).
  import Icon from './Icon.svelte';
  import { app, bedMm, presetDefaults, scanArea, setPreset, setPresetOption } from '../lib/store.svelte';
  import { t, presetName } from '../lib/i18n.svelte';
  import { estimate, fmtDuration } from '../lib/geometry';
  import type { ColorMode, Preset } from '../lib/types';

  let { part }: { part: 'preset' | 'color' | 'dpi' } = $props();

  const presets: { id: Preset; icon: string }[] = [
    { id: 'photos', icon: 'photos' },
    { id: 'document', icon: 'file' },
    { id: 'raw', icon: 'glass' },
  ];
  const colors: ColorMode[] = ['color', 'gray', 'bw', 'original'];
  const defaults = $derived(presetDefaults(app.preset));

  // A sensible subset of the scanner's resolutions, each with what it is good for.
  const purpose: Record<number, string> = { 150: 'dpi.150', 200: 'dpi.150', 300: 'dpi.300', 600: 'dpi.600', 1200: 'dpi.1200', 2400: 'dpi.2400' };
  const dpis = $derived.by(() => {
    const all = app.status?.scanner.resolutions ?? [150, 300, 600, 1200, 2400];
    const list = all.filter((d) => d >= 150 && d <= 2400);
    if (!list.includes(defaults.dpi)) list.push(defaults.dpi);
    return list.sort((a, b) => a - b);
  });
  const est = $derived(estimate(scanArea(), defaults.dpi, bedMm(), defaults.color === 'color' || defaults.color === 'original'));
  const mp = (v: number) => (v >= 10 ? Math.round(v) : v.toFixed(1));
</script>

{#if part === 'preset'}
  <div class="seg preset" role="radiogroup" aria-label={t('scan.presetGroup')}>
    {#each presets as p}
      <button role="radio" aria-checked={app.preset === p.id} class:on={app.preset === p.id} onclick={() => setPreset(p.id)} title={t(`preset.${p.id}.hint`)}>
        <Icon name={p.icon} size={15} />{presetName(p.id)}
      </button>
    {/each}
  </div>
{:else if part === 'color'}
  <div class="seg" role="radiogroup" aria-label={t('scan.colorGroup')}>
    {#each colors as c}
      <button role="radio" aria-checked={defaults.color === c} class:on={defaults.color === c} onclick={() => setPresetOption({ color: c })} title={t(`color.${c}.hint`)}>
        {t(`color.${c}`)}
      </button>
    {/each}
  </div>
{:else}
  <div class="dpi">
    <label class="sel">
      <span class="sr-only">{t('scan.resolution')}</span>
      <select value={defaults.dpi} onchange={(e) => setPresetOption({ dpi: +e.currentTarget.value })} aria-label={t('scan.resolution')}>
        {#each dpis as d}
          <option value={d}>{d} dpi{purpose[d] ? ' · ' + t(purpose[d] as 'dpi.300') : ''}</option>
        {/each}
      </select>
    </label>
    <span class="est" title={t('scan.estimateHint')}>
      ≈ {fmtDuration(est.seconds)} · {mp(est.megapixels)} MP · {est.mb < 1 ? est.mb.toFixed(1) : Math.round(est.mb)} MB
    </span>
  </div>
{/if}

<style>
  .preset button { padding: 0 12px 0 10px; }
  .dpi { display: grid; gap: 4px; }
  .sel select { height: 36px; min-width: 210px; width: 100%; padding: 0 10px; }
  .est { font-size: 12px; color: var(--text-faint); font-variant-numeric: tabular-nums; white-space: nowrap; padding-left: 2px; }
</style>
