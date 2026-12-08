<script lang="ts">
  import Icon from './Icon.svelte';
  import { app, dismiss } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';
</script>

<div class="toasts" aria-live="polite">
  {#each app.toasts as toast (toast.id)}
    <div class="toast {toast.kind}">
      <Icon name={toast.icon ?? (toast.kind === 'error' || toast.kind === 'warning' ? 'alert' : toast.kind === 'success' ? 'check' : 'sparkle')} size={16} />
      <span>{toast.text}</span>
      {#if toast.action}
        <button class="act" onclick={() => { toast.action?.run(); dismiss(toast.id); }}>{toast.action.label}</button>
      {/if}
      <button onclick={() => dismiss(toast.id)} aria-label={t('common.dismiss')}><Icon name="x" size={14} /></button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    bottom: 18px;
    left: 50%;
    transform: translateX(-50%);
    display: grid;
    gap: 8px;
    z-index: 100;
    width: min(440px, calc(100vw - 24px));
    pointer-events: none;
  }
  .toast {
    pointer-events: auto;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 10px 10px 14px;
    border-radius: var(--radius);
    background: var(--bg-elev-2);
    border: 1px solid var(--line-strong);
    box-shadow: var(--shadow);
    animation: pop 0.2s var(--ease);
    font-weight: 500;
  }
  .toast span { flex: 1; }
  .toast.error { border-color: color-mix(in srgb, var(--danger) 50%, transparent); }
  .toast.error :global(svg:first-child) { color: var(--danger); }
  .toast.success :global(svg:first-child) { color: var(--ok); }
  .toast.warning { border-color: color-mix(in srgb, var(--warn) 60%, transparent); }
  .toast.warning :global(svg:first-child) { color: var(--warn); }
  .toast.info :global(svg:first-child) { color: var(--accent-text); }
  .toast button.act { width: auto; padding: 4px 10px; color: var(--accent-text); font-weight: 600; border: 1px solid color-mix(in srgb, var(--accent) 45%, transparent); }
  .toast button { color: var(--text-faint); display: grid; place-items: center; width: 24px; height: 24px; border-radius: 6px; }
  .toast button:hover { background: var(--bg-hover); color: var(--text); }
</style>
