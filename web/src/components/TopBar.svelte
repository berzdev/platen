<script lang="ts">
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';
  import { app, busy } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';

  let { onSettings, onMenu, onHelp }: { onSettings: () => void; onMenu: () => void; onHelp: () => void } =
    $props();

  const sc = $derived(app.status?.scanner);
  const connected = $derived(app.online && !!sc?.connected);
  const working = $derived(connected && busy());
  const model = $derived(sc?.model ? sc.model.replace(/^CanoScan\s+/i, '') : t('scanner.connected'));
  const stateText = $derived.by(() => {
    const j = app.job;
    if (j?.state === 'scanning') return `${j.kind === 'preview' ? t('status.previewing') : t('status.scanning')} ${Math.round(j.progress * 100)}%`;
    if (j?.state === 'processing') return t('status.processing');
    return working ? t('status.busy') : t('status.ready');
  });
</script>

<header class="top">
  <button class="btn ghost icon menu" onclick={onMenu} aria-label={t('projects.title')}>
    <Icon name="menu" />
  </button>
  <div class="brand">
    <Logo />
    <span class="name">platen</span>
    <span class="tag">{t('app.tagline')}</span>
  </div>

  <div class="spacer"></div>

  <div
    class="pill"
    class:ok={connected && !working}
    class:busy={working}
    class:bad={!connected}
    title={sc?.id ?? ''}
    role="status"
  >
    <span class="dot"></span>
    {#if !app.online}
      {t('status.connecting')}
    {:else if connected}
      <span class="model">{model}</span>
      <span class="state">{stateText}</span>
    {:else}
      {t('scanner.none')}
    {/if}
  </div>

  <button class="btn ghost icon" onclick={onHelp} aria-label={t('shortcuts.title')} title="?">
    <Icon name="help" />
  </button>
  <button class="btn ghost icon" onclick={onSettings} aria-label={t('settings.title')}>
    <Icon name="settings" />
  </button>
</header>

<style>
  .top {
    height: 56px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 12px 0 16px;
    border-bottom: 1px solid var(--line);
    background: color-mix(in srgb, var(--bg-elev) 85%, transparent);
    backdrop-filter: blur(12px);
    position: relative;
    z-index: 5;
  }
  .brand { display: flex; align-items: center; gap: 10px; }
  .name { font-weight: 700; font-size: 18px; letter-spacing: -0.02em; }
  .tag { color: var(--text-faint); font-size: 13px; padding-left: 10px; border-left: 1px solid var(--line); }
  .spacer { flex: 1; }
  .menu { display: none; }

  .pill {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 12px;
    border-radius: 15px;
    font-size: 13px;
    font-weight: 500;
    border: 1px solid var(--line);
    background: var(--bg-elev-2);
    margin-right: 4px;
    white-space: nowrap;
  }
  .pill .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--text-faint); flex: none; }
  .pill .state { color: var(--text-faint); font-variant-numeric: tabular-nums; }
  .pill.ok .dot { background: var(--ok); box-shadow: 0 0 0 3px var(--ok-soft); }
  .pill.busy .dot { background: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); animation: blink 1.2s infinite; }
  .pill.busy .state { color: var(--accent-text); }
  .pill.bad { color: var(--danger); border-color: color-mix(in srgb, var(--danger) 35%, transparent); background: var(--danger-soft); }
  .pill.bad .dot { background: var(--danger); animation: blink 1.6s infinite; }
  @keyframes blink { 50% { opacity: 0.3; } }

  @media (max-width: 760px) {
    .top { padding: 0 6px 0 4px; gap: 4px; }
    .menu { display: inline-flex; }
    .tag, .model { display: none; }
  }
</style>
