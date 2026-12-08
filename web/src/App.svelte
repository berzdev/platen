<script lang="ts">
  import TopBar from './components/TopBar.svelte';
  import ProjectList from './components/ProjectList.svelte';
  import Bed from './components/Bed.svelte';
  import ScanBar from './components/ScanBar.svelte';
  import ScanOptions from './components/ScanOptions.svelte';
  import ItemGrid from './components/ItemGrid.svelte';
  import ItemViewer from './components/ItemViewer.svelte';
  import ExportDialog from './components/ExportDialog.svelte';
  import SettingsDrawer from './components/SettingsDrawer.svelte';
  import Shortcuts from './components/Shortcuts.svelte';
  import Modal from './components/Modal.svelte';
  import Toasts from './components/Toasts.svelte';
  import { app, busy, cancelScan, connect, deleteItems, preview, scan, setPreset } from './lib/store.svelte';
  import { t } from './lib/i18n.svelte';
  import type { Preset } from './lib/types';

  let viewer = $state<number | null>(null);
  let showExport = $state(false);
  let showSettings = $state(false);
  let showHelp = $state(false);
  let showProjects = $state(false); // mobile drawer
  let showOptions = $state(false); // mobile bottom sheet

  $effect(() => {
    connect();
  });

  const modalOpen = $derived(viewer !== null || showExport || showSettings || showHelp || showOptions);

  // Focus left on a button by a mouse click must not steal Space from scanning; focus moved
  // there with Tab (keyboard users) keeps the normal button behaviour.
  let focusByPointer = false;
  function onPointerDown() {
    focusByPointer = true;
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Tab') focusByPointer = false;
    if (e.defaultPrevented) return;
    const el = e.target instanceof Element ? e.target : null;
    if (el?.closest('input, textarea, select, [contenteditable]')) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;

    if (e.key === 'Escape') {
      // One layer per press: dialogs first (the viewer handles its own Esc), then the rest.
      if (showHelp) showHelp = false;
      else if (showExport) showExport = false;
      else if (showSettings) showSettings = false;
      else if (showOptions) showOptions = false;
      else if (viewer !== null) return;
      else if (showProjects) showProjects = false;
      else if (app.job?.state === 'scanning') cancelScan();
      else if (app.selRegion !== null) app.selRegion = null;
      else if (app.selected.length) app.selected = [];
      else return;
      e.preventDefault();
      return;
    }
    if (e.key === '?') {
      showHelp = !showHelp;
      e.preventDefault();
      return;
    }
    if (modalOpen) return; // the viewer handles its own keys

    const space = e.key === ' ' || e.code === 'Space';
    const del = e.key === 'Backspace' || e.key === 'Delete';
    // Space/Delete on a focused control belongs to that control.
    if ((space || del) && !focusByPointer && el?.closest('button, [role=button], [role=slider], a')) return;

    if (space) {
      e.preventDefault();
      if (!e.repeat && !showProjects) scan();
    } else if (e.key === 'p' || e.key === 'P') {
      if (!busy()) preview();
    } else if (e.key === '1' || e.key === '2' || e.key === '3') {
      setPreset((['photos', 'document', 'raw'] as Preset[])[+e.key - 1]);
    } else if (del) {
      e.preventDefault();
      if (app.selRegion !== null) {
        app.regions = app.regions.filter((r) => r.uid !== app.selRegion);
        app.selRegion = null;
      } else if (app.selected.length) {
        const ids = [...app.selected];
        if (ids.length === 1 || confirm(t('items.deleteConfirm', { n: ids.length }))) deleteItems(ids);
      }
    }
  }
</script>

<svelte:window onkeydown={onKey} onpointerdown={onPointerDown} />

<div class="app">
  <TopBar
    onSettings={() => (showSettings = true)}
    onMenu={() => (showProjects = !showProjects)}
    onHelp={() => (showHelp = true)}
  />
  {#if app.status?.storage?.volatile}
    <div class="banner">{t('warn.volatile', { path: app.status.storage.path })}</div>
  {:else if app.status?.storage?.free_bytes != null && app.status.storage.free_bytes < 2e9}
    <div class="banner">{t('warn.lowSpace', { gb: (app.status.storage.free_bytes / 1e9).toFixed(1) })}</div>
  {/if}
  {#if app.status && !app.status.worker.available}
    <div class="banner">{t('warn.noWorker')}</div>
  {/if}
  <div class="main">
    <div class="projects" class:open={showProjects}>
      <ProjectList onPicked={() => (showProjects = false)} />
    </div>
    {#if showProjects}
      <div class="scrim" role="presentation" onclick={() => (showProjects = false)}></div>
    {/if}
    <main class="center">
      <Bed />
      <ScanBar onOptions={() => (showOptions = true)} />
    </main>
    <div class="items">
      <ItemGrid onOpen={(i) => (viewer = i)} onExport={() => (showExport = true)} />
    </div>
  </div>
</div>

{#if viewer !== null}
  <ItemViewer bind:index={viewer} onClose={() => (viewer = null)} />
{/if}
{#if showExport}
  <ExportDialog onClose={() => (showExport = false)} />
{/if}
{#if showSettings}
  <SettingsDrawer
    onClose={() => (showSettings = false)}
    onShortcuts={() => { showSettings = false; showHelp = true; }}
  />
{/if}
{#if showOptions}
  <Modal title={t('scan.options')} variant="sheet" onClose={() => (showOptions = false)}>
    <div class="sheet">
      <span class="label-caps">{t('scan.presetGroup')}</span>
      <ScanOptions part="preset" />
      <span class="label-caps">{t('scan.colorGroup')}</span>
      <ScanOptions part="color" />
      <span class="label-caps">{t('scan.resolution')}</span>
      <ScanOptions part="dpi" />
    </div>
  </Modal>
{/if}
{#if showHelp}
  <Shortcuts onClose={() => (showHelp = false)} />
{/if}
<Toasts />

<style>
  .app { height: 100%; display: flex; flex-direction: column; }
  .banner {
    padding: 8px 16px; text-align: center; font-weight: 600; font-size: 13px;
    background: color-mix(in srgb, var(--warn) 18%, var(--bg-elev));
    border-bottom: 1px solid color-mix(in srgb, var(--warn) 45%, transparent);
  }
  .main {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 264px minmax(0, 1fr) 340px;
    position: relative;
  }
  .projects, .items { min-height: 0; }
  .center { min-width: 0; min-height: 0; display: flex; flex-direction: column; padding: 16px 18px 14px; }
  .scrim { display: none; }
  .sheet { display: grid; gap: 10px; padding: 14px 18px 22px; }
  .sheet :global(.seg) { width: 100%; }
  .sheet :global(.seg button) { flex: 1; justify-content: center; padding: 0 6px; }
  .sheet :global(.label-caps) { margin-top: 6px; }

  @media (min-width: 1600px) {
    .main { grid-template-columns: 300px minmax(0, 1fr) 420px; }
  }
  @media (max-width: 1100px) {
    .main { grid-template-columns: 220px minmax(0, 1fr) 270px; }
  }
  @media (max-width: 760px) {
    .main { grid-template-columns: minmax(0, 1fr); grid-template-rows: auto minmax(0, 1fr); }
    .center { padding: 8px 8px 4px; height: min(64vh, 560px); }
    .projects {
      position: absolute;
      inset: 0 auto 0 0;
      width: min(300px, 85vw);
      z-index: 20;
      transform: translateX(-100%);
      transition: transform 0.25s var(--ease);
      box-shadow: var(--shadow);
    }
    .projects.open { transform: none; }
    .scrim { display: block; position: absolute; inset: 0; z-index: 15; background: rgba(0, 0, 0, 0.45); }
    .items :global(.panel) { border-left: none; border-top: 1px solid var(--line); }
    .items :global(.grid) { grid-template-columns: repeat(auto-fill, minmax(96px, 1fr)); gap: 10px 8px; }
    .items :global(.tip) { display: none; }
  }
</style>
