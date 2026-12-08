<script lang="ts">
  import Icon from './Icon.svelte';
  import { app, bedMm, deleteItems, patchItem, reprocess, rollback } from '../lib/store.svelte';
  import { t, items as itemsText } from '../lib/i18n.svelte';
  import { api, downloadUrl } from '../lib/api';
  import type { Item, Rotation } from '../lib/types';

  let { onOpen, onExport }: { onOpen: (index: number) => void; onExport: () => void } = $props();

  const p = $derived(app.project);
  const list = $derived(p?.items ?? []);
  const selecting = $derived(app.selected.length > 0);
  let scroller = $state<HTMLDivElement>();
  let anchor = $state<string | null>(null); // for shift-click ranges

  // Keep the newest item in view when items are appended.
  let lastLen = 0;
  $effect(() => {
    const n = list.length;
    if (n > lastLen && lastLen > 0 && scroller) {
      const s = scroller;
      requestAnimationFrame(() => s.scrollTo({ top: s.scrollHeight, behavior: 'smooth' }));
    }
    lastLen = n;
  });

  const isSel = (id: string) => app.selected.includes(id);
  function toggle(id: string) {
    app.selected = isSel(id) ? app.selected.filter((x) => x !== id) : [...app.selected, id];
    anchor = id;
  }
  function range(id: string) {
    const ids = list.map((x) => x.id);
    const a = ids.indexOf(anchor ?? id), b = ids.indexOf(id);
    const [lo, hi] = a < b ? [a, b] : [b, a];
    app.selected = [...new Set([...app.selected, ...ids.slice(lo, hi + 1)])];
  }
  function click(e: MouseEvent, item: Item, i: number) {
    if (e.shiftKey) range(item.id);
    else if (e.ctrlKey || e.metaKey || selecting) toggle(item.id);
    else onOpen(i);
  }
  function selectAll() {
    app.selected = app.selected.length === list.length ? [] : list.map((x) => x.id);
  }

  function rotate(item: Item) {
    patchItem(item, { rotation: ((item.rotation + 90) % 360) as Rotation });
  }

  async function removeSelected() {
    const ids = [...app.selected];
    if (ids.length > 1 && !confirm(t('items.deleteConfirm', { n: ids.length }))) return;
    await deleteItems(ids);
  }

  // Placeholder shape while processing: photos ~4:3, documents A4, raw the bed.
  function ratio(item: Item): number {
    if (item.width && item.height) return item.width / item.height;
    if (item.kind === 'document') return 1 / 1.414;
    if (item.kind === 'raw') return bedMm()[0] / bedMm()[1];
    return 4 / 3;
  }
  const warnLabel = (w: string) => (w === 'cut' ? t('warn.cut') : w === 'small' ? t('warn.small') : w);
  const warnHint = (w: string) => (w === 'cut' ? t('warn.cutHint') : w === 'small' ? t('warn.smallHint') : w);
  const kindIcon = { photo: 'image', document: 'file', raw: 'glass' } as const;

  // ---- drag & drop reorder (documents: the order is the PDF page order) ----
  let dragId = $state<string | null>(null);
  let overId = $state<string | null>(null);
  let overAfter = $state(false);
  function onDragStart(e: DragEvent, item: Item) {
    dragId = item.id;
    e.dataTransfer?.setData('text/plain', item.id);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
  }
  function onDragOver(e: DragEvent, item: Item) {
    if (!dragId) return;
    e.preventDefault();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    overId = item.id;
    overAfter = e.clientX > r.left + r.width / 2;
  }
  async function onDrop(e: DragEvent) {
    e.preventDefault();
    if (!p || !dragId || !overId || dragId === overId) return reset();
    // dragging a selected item moves the whole selection
    const moving = isSel(dragId) ? list.filter((x) => isSel(x.id)).map((x) => x.id) : [dragId];
    if (moving.includes(overId)) return reset();
    const order = list.map((x) => x.id).filter((id) => !moving.includes(id));
    let at = order.indexOf(overId);
    if (overAfter) at++;
    order.splice(at, 0, ...moving);
    const byId = new Map(list.map((x) => [x.id, x]));
    p.items = order.map((id) => byId.get(id)!);
    reset();
    try {
      await api.updateProject(p.id, { order });
    } catch (err) {
      rollback(err);
    }
  }
  function reset() {
    dragId = overId = null;
  }
</script>

<section class="panel">
  <div class="head">
    {#if selecting}
      <div class="selbar">
        <button class="btn ghost sm icon" onclick={() => (app.selected = [])} aria-label={t('items.clearSelection')} title={t('items.clearSelection') + ' (Esc)'}><Icon name="x" size={16} /></button>
        <strong>{t('items.selected', { n: app.selected.length })}</strong>
        <span class="grow"></span>
        <button class="btn sm ghost danger" onclick={removeSelected} title={t('items.delete') + ' (Del)'} aria-label={t('items.delete')}><Icon name="trash" size={15} /></button>
        <button class="btn sm primary" onclick={onExport}><Icon name="download" size={15} />{t('export.button')}</button>
      </div>
    {:else}
      <h2 class="label-caps">{t('items.title')}</h2>
      {#if p}<span class="count mono">{list.length}</span>{/if}
      <span class="grow"></span>
      {#if list.length}
        <button class="btn sm ghost icon" onclick={selectAll} title={t('items.selectAll')} aria-label={t('items.selectAll')}><Icon name="checkSquare" size={16} /></button>
      {/if}
      <button class="btn sm" disabled={!list.length} onclick={onExport}><Icon name="download" size={15} />{t('export.button')}</button>
    {/if}
  </div>

  <div class="grid" bind:this={scroller} role="list" ondragend={reset}>
    {#each list as item, i (item.id)}
      {@const sel = isSel(item.id)}
      <div
        class="tile {item.kind}"
        class:sel
        class:selecting
        class:dragging={dragId === item.id || (!!dragId && sel && isSel(dragId))}
        class:over-before={overId === item.id && !overAfter && dragId !== item.id}
        class:over-after={overId === item.id && overAfter && dragId !== item.id}
        role="listitem"
        draggable="true"
        ondragstart={(e) => onDragStart(e, item)}
        ondragover={(e) => onDragOver(e, item)}
        ondrop={onDrop}
      >
        <button
          class="thumb"
          onclick={(e) => click(e, item, i)}
          aria-label={t('viewer.itemN', { n: i + 1, total: list.length })}
          aria-pressed={selecting ? sel : undefined}
        >
          {#if item.state === 'ready' && item.thumb}
            <img src={item.thumb} alt="" loading="lazy" draggable="false" style:aspect-ratio={ratio(item)} />
          {:else if item.state === 'error'}
            <div class="ph err" class:tall={ratio(item) < 1} style:aspect-ratio={ratio(item)}>
              <Icon name="alert" size={20} /><span>{t('items.error')}</span>
            </div>
          {:else}
            <div class="ph shimmer" class:tall={ratio(item) < 1} style:aspect-ratio={ratio(item)}></div>
          {/if}
        </button>

        <button class="check" class:on={sel} onclick={() => toggle(item.id)} aria-label={t('items.select')} aria-pressed={sel}>
          {#if sel}<Icon name="check" size={13} stroke={3} />{/if}
        </button>

        {#if item.state === 'error'}
          <button class="retry btn sm" onclick={() => reprocess(item)}><Icon name="reshoot" size={13} />{t('common.retry')}</button>
        {/if}

        <div class="hover">
          <button class="mini" title={t('items.rotate')} aria-label={t('items.rotate')} onclick={() => rotate(item)}><Icon name="rotate" size={14} /></button>
          {#if item.image}
            <a class="mini" title={t('items.download')} aria-label={t('items.download')} href={downloadUrl(item.image)} download><Icon name="download" size={14} /></a>
          {/if}
          <button class="mini danger" title={t('items.delete')} aria-label={t('items.delete')} onclick={() => deleteItems([item.id])}><Icon name="trash" size={14} /></button>
        </div>

        <div class="foot">
          <span class="num mono">{i + 1}</span>
          <Icon name={kindIcon[item.kind]} size={12} />
          {#each item.warnings as w}
            <span class="warn" title={warnHint(w)}><Icon name={w === 'cut' ? 'scissors' : 'alert'} size={11} />{warnLabel(w)}</span>
          {/each}
          {#if item.state === 'processing'}<span class="spin" title={t('items.processing')}></span>{/if}
        </div>
      </div>
    {:else}
      <div class="empty">
        <Icon name="photos" size={28} stroke={1.4} />
        <p>{p ? t('items.empty') : t('items.noProject')}</p>
      </div>
    {/each}
  </div>
  {#if list.length > 1 && !selecting}
    <p class="tip">{t('items.tip')}</p>
  {/if}
  {#if p && list.length}
    <span class="sr-only" aria-live="polite">{itemsText(list.length)}</span>
  {/if}
</section>

<style>
  .panel {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    background: var(--bg-elev);
    border-left: 1px solid var(--line);
  }
  .head { display: flex; align-items: center; gap: 8px; padding: 12px 12px 8px 16px; min-height: 52px; }
  .count { color: var(--text-faint); }
  .grow { flex: 1; }
  .selbar { display: flex; align-items: center; gap: 6px; width: 100%; animation: pop 0.15s var(--ease); }
  .selbar strong { font-size: 13px; }
  .grid {
    flex: 1;
    overflow-y: auto;
    padding: 4px 12px 16px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(124px, 1fr));
    gap: 14px 12px;
    align-content: start;
  }
  .tile { position: relative; transition: opacity 0.15s; animation: pop 0.25s var(--ease); }
  .tile.dragging { opacity: 0.35; }
  .tile.over-before::before, .tile.over-after::after {
    content: '';
    position: absolute;
    top: 0;
    bottom: 24px;
    width: 3px;
    border-radius: 2px;
    background: var(--accent);
  }
  .tile.over-before::before { left: -8px; }
  .tile.over-after::after { right: -8px; }
  .thumb {
    display: flex;
    align-items: center;
    justify-content: center;
    width: 100%;
    aspect-ratio: 1;
    padding: 8px;
    border-radius: 10px;
    background: var(--bg-elev-2);
    border: 1px solid var(--line);
    transition: border-color 0.15s, box-shadow 0.15s, background 0.15s;
  }
  .tile:hover .thumb { border-color: var(--line-strong); }
  .tile.sel .thumb { border-color: var(--accent); background: var(--accent-soft); box-shadow: 0 0 0 2px var(--accent-soft); }
  .thumb img, .ph {
    display: block;
    max-width: 100%;
    max-height: 100%;
    border-radius: 2px;
    box-shadow: 0 3px 10px rgba(0, 0, 0, 0.35), 0 0 0 1px rgba(0, 0, 0, 0.08);
  }
  .ph { width: 100%; height: auto; }
  .ph.tall { width: auto; height: 100%; }
  .document .thumb img { background: #fff; }
  .shimmer {
    background: linear-gradient(100deg, var(--bg-hover) 30%, var(--line-strong) 50%, var(--bg-hover) 70%);
    background-size: 200% 100%;
    animation: shimmer 1.3s linear infinite;
  }
  .err {
    display: grid;
    place-items: center;
    align-content: center;
    gap: 4px;
    color: var(--danger);
    background: var(--danger-soft);
    font-size: 12px;
    font-weight: 600;
    box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--danger) 40%, transparent);
  }
  .retry { position: absolute; left: 50%; bottom: 34px; transform: translateX(-50%); height: 26px; font-size: 12px; gap: 4px; }
  .check {
    position: absolute;
    top: 6px;
    left: 6px;
    width: 22px;
    height: 22px;
    border-radius: 6px;
    display: grid;
    place-items: center;
    background: rgba(12, 14, 18, 0.55);
    border: 1.5px solid rgba(255, 255, 255, 0.85);
    color: var(--accent-ink);
    opacity: 0;
    transition: opacity 0.15s, background 0.15s;
  }
  .check.on { background: var(--accent); border-color: var(--accent); opacity: 1; }
  .tile:hover .check, .tile:focus-within .check, .tile.selecting .check { opacity: 1; }
  .foot { display: flex; align-items: center; gap: 5px; height: 24px; padding: 0 2px; font-size: 12px; color: var(--text-dim); overflow: hidden; }
  .num { min-width: 1.2em; }
  .warn {
    display: inline-flex; align-items: center; gap: 2px;
    padding: 0 6px; height: 18px; border-radius: 999px;
    background: color-mix(in srgb, var(--warn) 16%, transparent);
    color: var(--warn); font-size: 11px; font-weight: 600;
  }
  .foot .spin { width: 10px; height: 10px; margin-left: auto; }
  .hover {
    position: absolute;
    top: 6px;
    right: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    opacity: 0;
    transform: translateX(4px);
    transition: opacity 0.15s, transform 0.15s;
  }
  .tile:hover .hover, .tile:focus-within .hover { opacity: 1; transform: none; }
  .tile.selecting .hover { display: none; }
  @media (hover: none) and (pointer: coarse) { .check { opacity: 1; } .hover { display: none; } }
  .mini {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    display: grid;
    place-items: center;
    background: rgba(12, 14, 18, 0.78);
    color: #fff;
    backdrop-filter: blur(6px);
    transition: background 0.15s;
  }
  .mini:hover { background: rgba(12, 14, 18, 0.95); }
  .mini.danger:hover { background: var(--danger); }
  .empty { grid-column: 1 / -1; text-align: center; color: var(--text-faint); padding: 32px 12px; }
  .empty p { margin: 8px 0 0; }
  .tip { margin: 0; padding: 8px 16px 12px; font-size: 11.5px; color: var(--text-faint); border-top: 1px solid var(--line); }
</style>
