<script lang="ts">
  // Shows the raw shot with four draggable corner handles (fractions of the shot, clockwise from
  // the item's top-left). `flip` shows the shot rotated by 180° (settings.orientation); the corners
  // stay in scanner coordinates.
  import type { Corners, Point } from '../lib/types';
  import { t } from '../lib/i18n.svelte';
  import { orient } from '../lib/geometry';

  let { src, corners = $bindable(), flip = false }: { src: string; corners: Corners; flip?: boolean } = $props();

  let box = $state<HTMLDivElement>();
  let natural = $state({ w: 4, h: 3 });
  let rect = $state({ x: 0, y: 0, w: 0, h: 0 }); // displayed image rect inside the box
  let drag = $state<number | null>(null);

  function layout() {
    if (!box) return;
    const bw = box.clientWidth;
    const bh = box.clientHeight;
    const s = Math.min(bw / natural.w, bh / natural.h);
    const w = natural.w * s;
    const h = natural.h * s;
    rect = { x: (bw - w) / 2, y: (bh - h) / 2, w, h };
  }

  $effect(() => {
    if (!box) return;
    const ro = new ResizeObserver(layout);
    ro.observe(box);
    return () => ro.disconnect();
  });

  function toPx(p: Point): Point {
    const [x, y] = orient(p, flip);
    return [rect.x + x * rect.w, rect.y + y * rect.h];
  }

  function onDown(e: PointerEvent, i: number) {
    drag = i;
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    e.preventDefault();
  }
  function onMove(e: PointerEvent) {
    if (drag === null || !box) return;
    const b = box.getBoundingClientRect();
    const x = Math.min(1, Math.max(0, (e.clientX - b.left - rect.x) / rect.w));
    const y = Math.min(1, Math.max(0, (e.clientY - b.top - rect.y) / rect.h));
    const c = corners.map((p) => [...p]) as Corners;
    c[drag] = orient([x, y], flip);
    corners = c;
  }
  function onUp() {
    drag = null;
  }

  // Arrow keys nudge a focused handle by a few screen pixels (Shift: more).
  function onKey(e: KeyboardEvent, i: number) {
    const d = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (!d || !rect.w || !rect.h) return;
    e.preventDefault();
    e.stopPropagation(); // keep the viewer from paging on ←/→
    const px = (e.shiftKey ? 20 : 3) * (flip ? -1 : 1);
    const c = corners.map((p) => [...p]) as Corners;
    c[i] = [
      Math.min(1, Math.max(0, c[i][0] + (d[0] * px) / rect.w)),
      Math.min(1, Math.max(0, c[i][1] + (d[1] * px) / rect.h)),
    ];
    corners = c;
  }

  const poly = $derived(corners.map((p) => toPx(p).join(',')).join(' '));
  const mask = $derived(
    `M0,0 H${box?.clientWidth ?? 0} V${box?.clientHeight ?? 0} H0 Z M${corners.map((p) => toPx(p).join(',')).join(' L')} Z`,
  );
</script>

<div class="crop" bind:this={box} onpointermove={onMove} onpointerup={onUp} onpointercancel={onUp} role="application">
  <img
    {src}
    alt=""
    draggable="false"
    class:flip
    style:left="{rect.x}px"
    style:top="{rect.y}px"
    style:width="{rect.w}px"
    style:height="{rect.h}px"
    onload={(e) => {
      const im = e.currentTarget as HTMLImageElement;
      natural = { w: im.naturalWidth, h: im.naturalHeight };
      layout();
    }}
  />
  <svg class="overlay">
    <path d={mask} fill-rule="evenodd" class="shade" />
    <polygon points={poly} class="edge" />
    {#each corners as c, i}
      {@const [x, y] = toPx(c)}
      <circle
        cx={x}
        cy={y}
        r="14"
        class="handle"
        class:active={drag === i}
        role="slider"
        tabindex="0"
        aria-label={t('bed.corner', { n: i + 1 })}
        aria-valuenow={Math.round(c[0] * 100)}
        aria-valuetext="{Math.round(c[0] * 100)}%, {Math.round(c[1] * 100)}%"
        onpointerdown={(e) => onDown(e, i)}
        onkeydown={(e) => onKey(e, i)}
      />
      <circle cx={x} cy={y} r="4" class="dot" />
      {#if i === 0}<text x={x} y={y - 22} class="top">{t('viewer.cropTop')}</text>{/if}
    {/each}
  </svg>
</div>

<style>
  .crop { position: relative; width: 100%; height: 100%; touch-action: none; user-select: none; }
  img { position: absolute; object-fit: fill; pointer-events: none; }
  img.flip { transform: rotate(180deg); }
  .overlay { position: absolute; inset: 0; width: 100%; height: 100%; overflow: visible; }
  .shade { fill: rgba(0, 0, 0, 0.55); pointer-events: none; }
  .edge { fill: none; stroke: var(--accent); stroke-width: 2; pointer-events: none; }
  .handle {
    fill: color-mix(in srgb, var(--accent) 25%, transparent);
    stroke: var(--accent);
    stroke-width: 2;
    cursor: grab;
    transition: r 0.12s;
  }
  .handle:hover, .handle.active { r: 18; fill: color-mix(in srgb, var(--accent) 40%, transparent); }
  .handle.active { cursor: grabbing; }
  .dot { fill: #fff; pointer-events: none; }
  .top {
    fill: #fff; font-size: 11px; font-weight: 600; text-anchor: middle; pointer-events: none;
    paint-order: stroke; stroke: rgba(0, 0, 0, 0.7); stroke-width: 3px;
  }
</style>
