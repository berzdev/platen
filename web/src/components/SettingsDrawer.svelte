<script lang="ts">
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import {
    app, buttonAction, saveSettings, setButtonAction, setTheme, startLearning, stopLearning, type Theme,
  } from '../lib/store.svelte';
  import { t, i18n, setLang, presetName, actionName } from '../lib/i18n.svelte';
  import type { ButtonAction, ColorMode, Preset } from '../lib/types';

  let { onClose, onShortcuts }: { onClose: () => void; onShortcuts: () => void } = $props();

  const st = $derived(app.status);
  const sc = $derived(st?.scanner);
  const settings = $derived(st?.settings);

  const presets: Preset[] = ['photos', 'document', 'raw'];
  const colors: ColorMode[] = ['color', 'gray', 'bw', 'original'];
  const actions: ButtonAction[] = ['photos', 'document', 'raw', 'preview', 'none'];
  const dpis = $derived((sc?.resolutions ?? [75, 150, 300, 600, 1200, 2400]).filter((d) => d >= 75));

  const buttonRows = $derived(Array.from({ length: sc?.buttons ?? 0 }, (_, i) => String(i + 1)));
  const label = (n: string) => sc?.button_labels?.[n] ?? null;

  // Highlight the row of the button pressed last (for 4 s, or until the next press while learning).
  let tick = $state(performance.now());
  $effect(() => {
    const iv = setInterval(() => (tick = performance.now()), 500);
    return () => clearInterval(iv);
  });
  const lit = $derived(
    app.lastButton && (app.learning || tick - app.lastButton.at < 4000) ? String(app.lastButton.button) : null,
  );

  // Learn mode: a press highlights its row and puts the focus on its action, ready to choose.
  let selects: Record<string, HTMLSelectElement> = {};
  $effect(() => {
    const b = app.lastButton;
    if (app.learning && b) selects[String(b.button)]?.focus();
  });

  // leaving the drawer ends learn mode (restores the mapping)
  $effect(() => () => stopLearning());

  const themes: { id: Theme; icon: string }[] = [
    { id: 'system', icon: 'monitor' },
    { id: 'dark', icon: 'moon' },
    { id: 'light', icon: 'sun' },
  ];

  function gb(b: number | null | undefined) {
    return b == null ? '—' : `${(b / 1e9).toFixed(1)} GB`;
  }
</script>

<Modal title={t('settings.title')} variant="drawer" width="440px" {onClose}>
  <div class="content">
    <section>
      <h3 class="label-caps">{t('settings.scanner')}</h3>
      {#if sc?.connected}
        <dl>
          <dt>{t('settings.model')}</dt><dd>{[sc.vendor, sc.model].filter(Boolean).join(' ')}</dd>
          <dt>{t('settings.device')}</dt><dd class="mono" title={sc.id ?? ''}>{sc.id ?? '—'}</dd>
          <dt>{t('settings.bed')}</dt><dd class="mono">{sc.bed_mm[0].toFixed(0)} × {sc.bed_mm[1].toFixed(0)} mm</dd>
          <dt>{t('settings.resolutions')}</dt><dd class="mono">{sc.resolutions.join(' · ')}</dd>
          <dt>{t('settings.ocr')}</dt>
          <dd>{st?.worker.ocr ? st.worker.ocr_languages.join(', ') : t('settings.ocrNone')}</dd>
          {#if sc.sane_version}<dt>{t('settings.sane')}</dt><dd class="mono">{sc.sane_version}</dd>{/if}
        </dl>
      {:else}
        <p class="muted">{sc?.message ?? t('bed.noScanner.body')}</p>
      {/if}
    </section>

    {#if settings}
      <section>
        <h3 class="label-caps">{t('settings.orientation')}</h3>
        <p class="muted small">{t('settings.orientationHint')}</p>
        <div class="orient" role="radiogroup" aria-label={t('settings.orientation')}>
          {#each [0, 180] as const as o}
            <button class="ocard" class:on={settings.orientation === o} role="radio" aria-checked={settings.orientation === o}
              onclick={() => saveSettings({ orientation: o })}>
              <span class="mini-bed">
                {#if app.preview}
                  <img src={app.preview.image} alt="" style:transform="rotate({o}deg)" />
                {:else}
                  <span class="glyph" style:transform="rotate({o}deg)">Aa</span>
                {/if}
                <span class="you">{t('settings.you')}</span>
              </span>
              <span class="olabel"><strong>{o}°</strong>{o === 180 ? t('settings.rotated') : t('settings.asScanned')}</span>
            </button>
          {/each}
        </div>
      </section>

      <section>
        <h3 class="label-caps">{t('settings.scanning')}</h3>
        <div class="line">
          <span>{t('settings.autoPreview')}<small>{t('settings.autoPreviewHint')}</small></span>
          <button class="switch" class:on={settings.auto_preview} aria-pressed={settings.auto_preview}
            onclick={() => saveSettings({ auto_preview: !settings.auto_preview })} aria-label={t('settings.autoPreview')}></button>
        </div>
        <div class="presets">
          {#each presets as p}
            {@const d = settings.presets[p]}
            <span class="pname">{presetName(p)}</span>
            <select value={d.dpi} aria-label="{presetName(p)} – {t('scan.resolution')}"
              onchange={(e) => saveSettings({ presets: { [p]: { ...d, dpi: +e.currentTarget.value } } })}>
              {#each dpis as v}<option value={v}>{v} dpi</option>{/each}
            </select>
            <select value={d.color} aria-label="{presetName(p)} – {t('scan.colorGroup')}"
              onchange={(e) => saveSettings({ presets: { [p]: { ...d, color: e.currentTarget.value as ColorMode } } })}>
              {#each colors as c}<option value={c}>{t(`color.${c}`)}</option>{/each}
            </select>
          {/each}
        </div>
      </section>

      <section>
        <h3 class="label-caps">{t('settings.buttons')}</h3>
        {#if !sc?.connected}
          <p class="muted small">{t('settings.buttonsOffline')}</p>
        {:else if !buttonRows.length}
          <p class="muted small">{t('settings.buttonsNone')}</p>
        {:else}
          <p class="muted small">{t('settings.buttonsHint')}</p>
          <div class="buttons">
            {#each buttonRows as n}
              {@const name = label(n)}
              <div class="brow" class:lit={lit === n} class:off={buttonAction(n) === 'none'}>
                <span class="bnum" aria-hidden="true">{n}</span>
                <span class="bname">
                  <span class="blabel">{name ?? t('settings.buttonN', { n })}</span>
                  {#if lit === n}<small class="pressed">{t('settings.justPressed')}</small>
                  {:else if name}<small>{t('settings.buttonN', { n })}</small>{/if}
                </span>
                <select bind:this={selects[n]} value={buttonAction(n)} aria-label={name ? `${t('settings.buttonN', { n })} (${name})` : t('settings.buttonN', { n })}
                  onchange={(e) => setButtonAction(n, e.currentTarget.value as ButtonAction)}>
                  {#each actions as a}<option value={a}>{actionName(a)}</option>{/each}
                </select>
              </div>
            {/each}
          </div>
          {#if app.learning}
            <div class="callout" role="status">
              <span class="pulse"></span>
              <p>
                {#if app.lastButton}
                  <strong>{label(String(app.lastButton.button))
                    ? t('settings.learnGotNamed', { n: app.lastButton.button, name: label(String(app.lastButton.button)) ?? '' })
                    : t('settings.learnGot', { n: app.lastButton.button })}</strong>
                  {t('settings.learnAgain')}
                {:else}
                  <strong>{t('settings.learnWaiting')}</strong>
                  {t('settings.learnBody')}
                {/if}
              </p>
              <button class="btn sm" onclick={stopLearning}>{t('settings.learnDone')}</button>
            </div>
          {:else}
            <button class="btn" onclick={startLearning}><Icon name="hand" size={16} />{t('settings.learn')}</button>
          {/if}
        {/if}
      </section>
    {/if}

    <section>
      <h3 class="label-caps">{t('settings.app')}</h3>
      <div class="line">
        <span>{t('settings.language')}</span>
        <div class="seg">
          <button class:on={i18n.lang === 'de'} onclick={() => setLang('de')}>Deutsch</button>
          <button class:on={i18n.lang === 'en'} onclick={() => setLang('en')}>English</button>
        </div>
      </div>
      <div class="line">
        <span>{t('settings.theme')}</span>
        <div class="seg" role="radiogroup" aria-label={t('settings.theme')}>
          {#each themes as th}
            <button role="radio" aria-checked={app.theme === th.id} class:on={app.theme === th.id} onclick={() => setTheme(th.id)}>
              <Icon name={th.icon} size={14} />{t(`theme.${th.id}`)}
            </button>
          {/each}
        </div>
      </div>
      <button class="btn ghost" onclick={onShortcuts}><Icon name="keyboard" size={16} />{t('settings.shortcuts')}</button>
      <p class="faint small mono">
        {t('settings.version', { v: st?.version ?? '?' })}
        {#if st?.storage} · {st.storage.path} · {t('settings.free', { gb: gb(st.storage.free_bytes) })}{/if}
      </p>
    </section>
  </div>
</Modal>

<style>
  .content { padding: 4px 20px 24px; }
  section { padding: 18px 0; border-bottom: 1px solid var(--line); display: grid; gap: 12px; justify-items: start; }
  section:last-child { border-bottom: none; }
  dl { margin: 0; display: grid; grid-template-columns: auto 1fr; gap: 6px 16px; width: 100%; }
  dt { color: var(--text-dim); }
  dd { margin: 0; text-align: right; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .line { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; }
  .line small { display: block; color: var(--text-faint); font-size: 12px; }
  .small { font-size: 12.5px; margin: 0; }

  .orient { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; width: 100%; }
  .ocard {
    display: grid;
    gap: 8px;
    justify-items: center;
    padding: 12px 10px 10px;
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: var(--bg-elev-2);
    transition: border-color 0.15s, background 0.15s;
  }
  .ocard:hover { border-color: var(--line-strong); }
  .ocard.on { border-color: var(--accent); background: var(--accent-soft); }
  .mini-bed {
    position: relative;
    width: 72px;
    aspect-ratio: 216 / 297;
    border-radius: 4px;
    background: var(--glass);
    border: 2px solid var(--line-strong);
    overflow: hidden;
    display: grid;
    place-items: center;
  }
  .mini-bed img { width: 100%; height: 100%; object-fit: fill; }
  .glyph { font-weight: 800; font-size: 24px; color: var(--text-dim); }
  .you {
    position: absolute; left: 0; right: 0; bottom: 0;
    font-size: 9px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.06em;
    background: rgba(8, 10, 14, 0.7); color: #fff; padding: 1px 0; text-align: center;
  }
  .olabel { display: grid; justify-items: center; font-size: 12px; color: var(--text-dim); }
  .olabel strong { color: var(--text); font-size: 14px; }

  .presets { display: grid; grid-template-columns: 1fr auto auto; gap: 8px 8px; align-items: center; width: 100%; }
  .presets select { height: 32px; padding: 0 8px; font-size: 13px; }
  .pname { font-weight: 500; }

  .buttons { display: grid; gap: 6px; width: 100%; }
  .brow {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 6px 6px 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--line);
    background: var(--bg-elev-2);
    transition: border-color 0.2s, background 0.2s, box-shadow 0.2s;
  }
  .brow.lit { border-color: var(--accent); background: var(--accent-soft); box-shadow: 0 0 0 3px var(--accent-soft); animation: pop 0.3s var(--ease); }
  .bnum {
    width: 28px; height: 28px; border-radius: 50%; display: grid; place-items: center; flex: none;
    border: 2px solid var(--line-strong); font-weight: 700; font-size: 13px; color: var(--text-dim);
  }
  .lit .bnum { border-color: var(--accent); background: var(--accent); color: var(--accent-ink); }
  .bname { flex: 1; display: grid; font-weight: 500; min-width: 0; line-height: 1.25; }
  .blabel { font-weight: 600; letter-spacing: 0.02em; }
  .bname small { color: var(--text-faint); font-size: 11.5px; font-weight: 500; }
  .bname small.pressed { color: var(--accent-text); font-weight: 600; }
  .brow.off:not(.lit) .blabel { color: var(--text-dim); }
  .brow select { height: 32px; padding: 0 8px; font-size: 13px; }
  .callout {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px;
    width: 100%;
    border-radius: var(--radius);
    background: var(--accent-soft);
    border: 1px solid color-mix(in srgb, var(--accent) 35%, transparent);
  }
  .callout p { margin: 0; flex: 1; font-size: 13px; display: grid; }
  .pulse { width: 12px; height: 12px; border-radius: 50%; background: var(--accent); flex: none; animation: pulse 1.4s infinite; }
  @keyframes pulse { 0% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--accent) 60%, transparent); } 70% { box-shadow: 0 0 0 10px transparent; } 100% { box-shadow: 0 0 0 0 transparent; } }
</style>
