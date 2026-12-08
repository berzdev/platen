<script lang="ts">
  // Full-screen viewer: zoom (wheel / pinch / buttons) and pan to check scan quality at 100 %,
  // rotate, crop inside the raw shot, colour override, downloads, prev/next.
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import CropEditor from './CropEditor.svelte';
  import { app, deleteItems, flip, patchItem, reprocess } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';
  import { downloadUrl } from '../lib/api';
  import { userCorners } from '../lib/geometry';
  import type { ColorMode, Corners, Rotation } from '../lib/types';

  let { index = $bindable(), onClose }: { index: number; onClose: () => void } = $props();

  const proj = $derived(app.project);
  const total = $derived(proj?.items.length ?? 0);
  const item = $derived(proj?.items[index] ?? null);

  let showRaw = $state(false);
  let cropping = $state(false);
  let corners = $state<Corners>(full());

  $effect(() => {
    if (!proj || total === 0) onClose();
    else if (index >= total) index = total - 1;
  });

  function full(): Corners {
    return [[0, 0], [1, 0], [1, 1], [0, 1]];
  }

  function go(d: number) {
    if (!total) return;
    index = (index + d + total) % total;
    cropping = false;
  }

  function rotate() {
    if (item) patchItem(item, { rotation: ((item.rotation + 90) % 360) as Rotation });
  }
  function setColor(c: ColorMode | null) {
    if (item && item.color !== c) patchItem(item, { color: c });
  }
  function remove() {
    if (item) deleteItems([item.id]);
  }
  function startCrop() {
    if (!item) return;
    // start from what is used now: the user's corners, else what the worker detected (documents)
    const c = item.corners ?? item.detected_corners ?? full();
    // photos: keep the order (it decides the 90° steps); documents are auto-oriented by the worker
    corners = item.kind === 'photo' ? (c.map((p) => [...p]) as Corners) : userCorners(c, flip());
    cropping = true;
  }
  function applyCrop(c: Corners | null) {
    cropping = false;
    if (item) patchItem(item, { corners: c });
  }

  // ---- zoom & pan ----
  let stage = $state<HTMLDivElement>();
  let sw = $state(0);
  let sh = $state(0);
  let nat = $state({ w: 0, h: 0 });
  let s = $state(1); // CSS px per image px (1 = 100 %)
  let ox = $state(0);
  let oy = $state(0);
  let fitted = $state(true);

  // fit to the stage, but blow tiny items up at most 2× (beyond that only on request)
  const fitScale = $derived(nat.w && sw ? Math.min(2, (sw - 32) / nat.w, (sh - 32) / nat.h) : 1);

  function clampPan() {
    const w = nat.w * s, h = nat.h * s;
    ox = w <= sw ? (sw - w) / 2 : Math.min(0, Math.max(sw - w, ox));
    oy = h <= sh ? (sh - h) / 2 : Math.min(0, Math.max(sh - h, oy));
  }
  function fit() {
    s = fitScale;
    fitted = true;
    clampPan();
  }
  function zoomAt(f: number, mx = sw / 2, my = sh / 2) {
    const ns = Math.min(8, Math.max(Math.min(fitScale, 1) * 0.5, s * f));
    ox = mx - ((mx - ox) * ns) / s;
    oy = my - ((my - oy) * ns) / s;
    s = ns;
    fitted = false;
    clampPan();
  }
  function actual(mx = sw / 2, my = sh / 2) {
    zoomAt(1 / s, mx, my);
  }
  $effect(() => {
    void sw; void sh;
    if (fitted) fit();
    else clampPan();
  });

  function local(e: { clientX: number; clientY: number }) {
    const b = stage!.getBoundingClientRect();
    return [e.clientX - b.left, e.clientY - b.top];
  }
  $effect(() => {
    const el = stage;
    if (!el) return;
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const [mx, my] = local(e);
      zoomAt(Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0018)), mx, my);
    };
    el.addEventListener('wheel', wheel, { passive: false });
    return () => el.removeEventListener('wheel', wheel);
  });

  const ptrs = new Map<number, { x: number; y: number }>();
  let pinch = 0;
  function pdown(e: PointerEvent) {
    stage?.setPointerCapture(e.pointerId);
    ptrs.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (ptrs.size === 2) {
      const [a, b] = [...ptrs.values()];
      pinch = Math.hypot(a.x - b.x, a.y - b.y);
    }
  }
  function pmove(e: PointerEvent) {
    const prev = ptrs.get(e.pointerId);
    if (!prev) return;
    const cur = { x: e.clientX, y: e.clientY };
    ptrs.set(e.pointerId, cur);
    if (ptrs.size === 1) {
      ox += cur.x - prev.x;
      oy += cur.y - prev.y;
      fitted = false;
      clampPan();
    } else if (ptrs.size === 2) {
      const [a, b] = [...ptrs.values()];
      const d = Math.hypot(a.x - b.x, a.y - b.y);
      const [mx, my] = local({ clientX: (a.x + b.x) / 2, clientY: (a.y + b.y) / 2 });
      if (pinch) zoomAt(d / pinch, mx, my);
      pinch = d;
    }
  }
  function pup(e: PointerEvent) {
    ptrs.delete(e.pointerId);
    pinch = 0;
  }
  function dbl(e: MouseEvent) {
    const [mx, my] = local(e);
    if (Math.abs(s - 1) < 0.01) fit();
    else actual(mx, my);
  }

  const src = $derived(item ? (showRaw ? item.raw : item.state === 'ready' ? item.image : null) : null);
  $effect(() => {
    void src;
    nat = { w: 0, h: 0 };
    fitted = true;
  });
  function loaded(e: Event) {
    const im = e.currentTarget as HTMLImageElement;
    nat = { w: im.naturalWidth, h: im.naturalHeight };
    fit();
  }

  const physical = $derived.by(() => {
    if (!item?.width || !item.dpi) return '';
    const cm = (px: number) => ((px / item.dpi) * 2.54).toFixed(1);
    return `${cm(item.width)} × ${cm(item.height)} cm`;
  });

  function onKey(e: KeyboardEvent) {
    if (e.defaultPrevented) return;
    if (e.target instanceof Element && e.target.closest('input, textarea, select')) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      if (cropping) cropping = false;
      else onClose();
    } else if (cropping) {
      if (e.key === 'Enter') applyCrop(corners);
      else return;
    } else if (e.key === 'ArrowLeft') go(-1);
    else if (e.key === 'ArrowRight') go(1);
    else if (e.key === 'r' || e.key === 'R') rotate();
    else if (e.key === '+' || e.key === '=') zoomAt(1.25);
    else if (e.key === '-') zoomAt(0.8);
    else if (e.key === '0') fit();
    else if (e.key === '1') actual();
    else if (e.key === 'o' || e.key === 'O') showRaw = !showRaw;
    else if (e.key === 'Delete' || e.key === 'Backspace') remove();
    else return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }

  const colors: (ColorMode | null)[] = [null, 'color', 'gray', 'bw', 'original'];
</script>

<svelte:window onkeydown={onKey} />

<Modal variant="full" {onClose} title={t('viewer.title')}>
  {#if item && proj}
    <div class="viewer">
      <div class="bar">
        <div class="left">
          <button class="btn ghost icon" onclick={() => go(-1)} aria-label={t('viewer.prev')} title={t('viewer.prev') + ' (←)'}><Icon name="chevronLeft" /></button>
          <span class="pos mono">{t('viewer.itemN', { n: index + 1, total })}</span>
          <button class="btn ghost icon" onclick={() => go(1)} aria-label={t('viewer.next')} title={t('viewer.next') + ' (→)'}><Icon name="chevronRight" /></button>
        </div>
        <div class="mid">
          {#if cropping}
            <span class="hint">{t('viewer.cropHint')}</span>
          {:else}
            <div class="seg" role="radiogroup" aria-label={t('scan.colorGroup')}>
              {#each colors as c}
                <button role="radio" aria-checked={item.color === c} class:on={item.color === c} onclick={() => setColor(c)}
                  title={c ? t(`color.${c}.hint`) : t('viewer.colorDefaultHint')}>
                  {c ? t(`color.${c}`) : t('viewer.colorDefault')}
                </button>
              {/each}
            </div>
          {/if}
        </div>
        <div class="right">
          {#if cropping}
            <button class="btn ghost" onclick={() => (cropping = false)}>{t('common.cancel')}</button>
            <button class="btn" onclick={() => applyCrop(null)} title={t('viewer.cropResetHint')}><Icon name="wand" size={16} />{t('viewer.cropReset')}</button>
            <button class="btn primary" onclick={() => applyCrop(corners)}><Icon name="check" size={16} />{t('viewer.cropApply')}</button>
          {:else}
            <div class="zoom">
              <button class="btn ghost icon sm" onclick={() => zoomAt(0.8)} aria-label={t('viewer.zoomOut')} title={t('viewer.zoomOut') + ' (−)'}><Icon name="zoomOut" size={16} /></button>
              <button class="zl mono" onclick={() => (Math.abs(s - 1) < 0.01 ? fit() : actual())} title={t('viewer.zoomToggle')}>{Math.round(s * 100)}%</button>
              <button class="btn ghost icon sm" onclick={() => zoomAt(1.25)} aria-label={t('viewer.zoomIn')} title={t('viewer.zoomIn') + ' (+)'}><Icon name="zoomIn" size={16} /></button>
              <button class="btn ghost icon sm" onclick={fit} aria-label={t('viewer.fit')} title={t('viewer.fit') + ' (0)'}><Icon name="fit" size={15} /></button>
            </div>
            <span class="sep"></span>
            <button class="btn ghost icon" class:on={showRaw} onclick={() => (showRaw = !showRaw)} aria-pressed={showRaw} title={t('viewer.original') + ' (O)'} aria-label={t('viewer.original')}><Icon name="compare" /></button>
            <button class="btn ghost icon" title={t('viewer.crop')} aria-label={t('viewer.crop')} onclick={startCrop}><Icon name="crop" /></button>
            <button class="btn ghost icon" title={t('items.rotate') + ' (R)'} aria-label={t('items.rotate')} onclick={rotate}><Icon name="rotate" /></button>
            {#if item.image}
              <a class="btn ghost icon" href={downloadUrl(item.image)} download title={t('viewer.downloadResult')} aria-label={t('viewer.downloadResult')}><Icon name="download" /></a>
            {/if}
            <a class="btn ghost icon" href={downloadUrl(item.raw)} download title={t('viewer.downloadRaw')} aria-label={t('viewer.downloadRaw')}><Icon name="scanner" /></a>
            <button class="btn ghost icon danger" title={t('items.delete') + ' (Del)'} aria-label={t('items.delete')} onclick={remove}><Icon name="trash" /></button>
            <span class="sep"></span>
            <button class="btn ghost icon" title={t('common.close') + ' (Esc)'} aria-label={t('common.close')} onclick={onClose}><Icon name="x" /></button>
          {/if}
        </div>
      </div>

      {#if cropping}
        <div class="cropstage"><CropEditor src={item.raw} bind:corners flip={flip()} /></div>
      {:else}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class="stage"
          class:grab={nat.w * s > sw || nat.h * s > sh}
          bind:this={stage}
          bind:clientWidth={sw}
          bind:clientHeight={sh}
          onpointerdown={pdown}
          onpointermove={pmove}
          onpointerup={pup}
          onpointercancel={pup}
          ondblclick={dbl}
        >
          {#if src}
            {#key src}
              <img
                class:paper={!showRaw && item.kind === 'document'}
                class:flip={showRaw && flip()}
                class:ready={nat.w > 0}
                {src}
                alt=""
                draggable="false"
                onload={loaded}
                style:left="{ox}px"
                style:top="{oy}px"
                style:width="{nat.w * s}px"
                style:height="{nat.h * s}px"
                style:image-rendering={s >= 2 && !fitted ? 'pixelated' : 'auto'}
              />
            {/key}
          {:else if item.state === 'error'}
            <div class="state err"><Icon name="alert" size={28} /><p>{item.error ?? t('items.error')}</p>
              <button class="btn" onclick={() => reprocess(item)}>{t('common.retry')}</button></div>
          {:else}
            <div class="state"><span class="spinner"></span><p>{t('items.processing')}</p></div>
          {/if}
        </div>
      {/if}
      <div class="info">
        {#if showRaw && !cropping}<span class="tag">{t('viewer.originalTag')}</span>{/if}
        {#if item.width}<span class="mono">{item.width} × {item.height} px · {item.dpi} dpi · {physical}</span>{/if}
        {#each item.warnings as w}
          <span class="warn"><Icon name={w === 'cut' ? 'scissors' : 'alert'} size={12} />{w === 'cut' ? t('warn.cutHint') : w === 'small' ? t('warn.smallHint') : w}</span>
        {/each}
      </div>
    </div>
  {/if}
</Modal>

<style>
  .viewer { height: 100%; display: flex; flex-direction: column; color: #e9ecf2; }
  .bar {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 12px;
    padding: 10px 14px;
  }
  .bar .btn.ghost { color: #e9ecf2; }
  .bar .btn.ghost:hover { background: rgba(255, 255, 255, 0.08); }
  .bar .btn.ghost.danger { color: #ff8a8a; }
  .bar .btn.on { background: rgba(255, 255, 255, 0.16); }
  .left, .right { display: flex; align-items: center; gap: 4px; min-width: 0; }
  .right { justify-content: flex-end; }
  .pos { font-size: 13px; color: #b8c0d0; padding: 0 6px; white-space: nowrap; }
  .warn { display: inline-flex; align-items: center; gap: 4px; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; color: #f5c56b; background: rgba(245, 181, 68, 0.14); white-space: nowrap; }
  .hint { color: #b8c0d0; }
  .sep { width: 1px; height: 22px; background: rgba(255, 255, 255, 0.15); margin: 0 6px; }
  .zoom { display: flex; align-items: center; gap: 2px; }
  .zl { min-width: 52px; height: 30px; border-radius: 6px; color: #b8c0d0; font-size: 12px; }
  .zl:hover { background: rgba(255, 255, 255, 0.08); color: #fff; }
  .mid .seg { background: rgba(255, 255, 255, 0.06); border-color: rgba(255, 255, 255, 0.1); }
  .mid .seg button { color: #b8c0d0; }
  .mid .seg button.on { background: rgba(255, 255, 255, 0.16); color: #fff; }
  .stage { flex: 1; min-height: 0; position: relative; overflow: hidden; touch-action: none; cursor: zoom-in; }
  .stage.grab { cursor: grab; }
  .stage.grab:active { cursor: grabbing; }
  .stage img { position: absolute; max-width: none; opacity: 0; box-shadow: 0 20px 60px rgba(0, 0, 0, 0.6); user-select: none; }
  .stage img.ready { opacity: 1; transition: opacity 0.2s; }
  .stage img.paper { background: #fff; }
  .stage img.flip { transform: rotate(180deg); }
  .cropstage { flex: 1; min-height: 0; padding: 8px 24px 16px; }
  .state { position: absolute; inset: 0; display: grid; place-content: center; justify-items: center; gap: 10px; color: #b8c0d0; }
  .state.err { color: #ff8a8a; }
  .spinner {
    width: 30px; height: 30px; border-radius: 50%;
    border: 3px solid rgba(255, 255, 255, 0.15); border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
  }
  .info { display: flex; justify-content: center; align-items: center; flex-wrap: wrap; gap: 6px 10px; color: #9aa3b5; padding: 6px 12px 10px; min-height: 30px; font-size: 12.5px; }
  .tag { background: var(--accent); color: var(--accent-ink); padding: 1px 8px; border-radius: 999px; margin-right: 8px; font-weight: 700; }
  @media (max-width: 960px) {
    .bar { grid-template-columns: 1fr auto; }
    .mid { grid-column: 1 / -1; grid-row: 2; justify-self: center; }
    .zoom { display: none; }
  }
  @media (max-width: 560px) {
    .bar { grid-template-columns: 1fr; justify-items: center; padding: 6px; gap: 6px; }
    .right { flex-wrap: wrap; justify-content: center; }
    .sep { display: none; }
    .mid .seg button { padding: 0 8px; }
  }
</style>
