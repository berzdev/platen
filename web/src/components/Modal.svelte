<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  import { t } from '../lib/i18n.svelte';

  let {
    title,
    onClose,
    children,
    width = '480px',
    variant = 'dialog',
  }: {
    title?: string;
    onClose: () => void;
    children: Snippet;
    width?: string;
    variant?: 'dialog' | 'drawer' | 'full' | 'sheet';
  } = $props();

  // Move focus into the dialog on open and give it back to the opener on close.
  let panel = $state<HTMLDivElement>();
  $effect(() => {
    const prev = document.activeElement as HTMLElement | null;
    const first = panel?.querySelector<HTMLElement>(
      'button:not([disabled]), [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
    );
    (first ?? panel)?.focus();
    return () => prev?.focus?.();
  });
</script>

<div class="backdrop {variant}" role="presentation" onclick={(e) => e.target === e.currentTarget && onClose()}>
  <div class="panel {variant}" style:--w={width} role="dialog" aria-modal="true" aria-label={title} tabindex="-1" bind:this={panel}>
    {#if title && variant !== 'full'}
      <header>
        <h2>{title}</h2>
        <button class="btn ghost icon" onclick={onClose} aria-label={t('common.close')}><Icon name="x" /></button>
      </header>
    {/if}
    <div class="body">{@render children()}</div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    background: rgba(5, 6, 9, 0.6);
    backdrop-filter: blur(4px);
    display: grid;
    place-items: center;
    animation: fade 0.18s ease-out;
    padding: 16px;
  }
  .backdrop.drawer { place-items: stretch end; padding: 0; }
  .backdrop.sheet { place-items: end stretch; padding: 0; }
  .backdrop.full { padding: 0; background: rgba(6, 7, 10, 0.965); backdrop-filter: blur(14px); }
  @keyframes fade { from { opacity: 0; } }
  .panel {
    width: min(var(--w), 100%);
    max-height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg-elev);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow);
    animation: pop 0.22s var(--ease);
    overflow: hidden;
  }
  .panel.drawer {
    height: 100%;
    border-radius: 0;
    border-width: 0 0 0 1px;
    animation: slide 0.25s var(--ease);
  }
  .panel.full {
    width: 100%;
    height: 100%;
    border: none;
    border-radius: 0;
    background: transparent;
    box-shadow: none;
    animation: none;
  }
  .panel.sheet {
    width: 100%;
    max-height: 85%;
    border-radius: var(--radius-lg) var(--radius-lg) 0 0;
    border-width: 1px 0 0;
    padding-bottom: env(safe-area-inset-bottom);
    animation: rise 0.25s var(--ease);
  }
  @keyframes rise { from { transform: translateY(40px); opacity: 0; } }
  @keyframes slide { from { transform: translateX(40px); opacity: 0; } }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 14px 12px 10px 20px;
    border-bottom: 1px solid var(--line);
  }
  h2 { margin: 0; font-size: 16px; }
  .body { overflow-y: auto; flex: 1; min-height: 0; display: flex; flex-direction: column; }
</style>
