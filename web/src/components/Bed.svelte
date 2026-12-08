<script lang="ts">
  // The scanner bed: latest preview (rotated per settings.orientation), the detected regions as
  // editable quadrilaterals, and the running scan growing over it with a sweeping light bar.
  // All region state is in scanner coordinates; only rendering and pointer input are rotated.
  import Icon from './Icon.svelte';
  import ScannerArt from './ScannerArt.svelte';
  import {
    app, bedMm, busy, cancelScan, flip as isFlipped, newUid, preview, regionsChanged, scannerReady,
    type EditRegion,
  } from '../lib/store.svelte';
  import { t, presetName } from '../lib/i18n.svelte';
  import {
    centroid, clamp01, estimate, fmtDuration, moveCorners, orient, rectCorners, rotateCorners, sizeMm,
  } from '../lib/geometry';
  import type { Corners, Point, RegionKind } from '../lib/types';

  const flip = $derived(isFlipped());
  const bed = $derived(bedMm());
  const ar = $derived(app.preview ? app.preview.width / app.preview.height : bed[0] / bed[1]);

  let fw = $state(0);
  let fh = $state(0);
  let frame = $state<HTMLDivElement>();

  const job = $derived(app.job);
  const scanning = $derived(!!job && (job.state === 'scanning' || job.state === 'processing'));
  const showLive = $derived(!!job && job.state !== 'error' && job.state !== 'cancelled');
  const previewing = $derived(!!job && job.kind === 'preview' && job.state === 'scanning');

  // Regions relevant for the current preset. Raw scans the whole glass, so nothing to edit.
  const kind = $derived<RegionKind | null>(app.preset === 'photos' ? 'photo' : app.preset === 'document' ? 'document' : null);
  const shown = $derived(kind ? app.regions.filter((r) => r.kind === kind) : []);
  const editable = $derived(!!kind && !scanning && !!app.preview);

  // ---- coordinate helpers ----
  const px = (p: Point): Point => {
    const [x, y] = orient(p, flip);
    return [x * fw, y * fh];
  };
  const pts = (c: Corners) => c.map((p) => px(p).join(',')).join(' ');
  /** pointer -> display fraction (clamped) */
  function frac(e: PointerEvent): Point {
    const b = frame!.getBoundingClientRect();
    return [clamp01((e.clientX - b.left) / b.width), clamp01((e.clientY - b.top) / b.height)];
  }

  // ---- interaction ----
  type Drag =
    | { mode: 'move'; uid: number; start: Point; orig: Corners; moved: boolean }
    | { mode: 'corner'; uid: number; k: number }
    | { mode: 'rotate'; uid: number; orig: Corners; a0: number; c: Point }
    | { mode: 'draw'; start: Point; cur: Point };
  let drag = $state<Drag | null>(null);

  const find = (uid: number) => app.regions.find((r) => r.uid === uid);

  function down(e: PointerEvent, d: Drag) {
    if (!editable || e.button > 0) return;
    e.preventDefault();
    e.stopPropagation();
    frame?.setPointerCapture(e.pointerId);
    if ('uid' in d) app.selRegion = d.uid;
    drag = d;
  }

  function startMove(e: PointerEvent, r: EditRegion) {
    down(e, { mode: 'move', uid: r.uid, start: frac(e), orig: r.corners, moved: false });
  }
  function startCorner(e: PointerEvent, r: EditRegion, k: number) {
    down(e, { mode: 'corner', uid: r.uid, k });
  }
  function startRotate(e: PointerEvent, r: EditRegion) {
    const c = px(centroid(r.corners));
    const b = frame!.getBoundingClientRect();
    const a0 = Math.atan2(e.clientY - b.top - c[1], e.clientX - b.left - c[0]);
    down(e, { mode: 'rotate', uid: r.uid, orig: r.corners, a0, c });
  }
  function startDraw(e: PointerEvent) {
    if (!editable || e.button > 0) return;
    app.selRegion = null;
    const p = frac(e);
    frame?.setPointerCapture(e.pointerId);
    drag = { mode: 'draw', start: p, cur: p };
  }

  function move(e: PointerEvent) {
    const d = drag;
    if (!d) return;
    if (d.mode === 'draw') {
      d.cur = frac(e);
      return;
    }
    const r = find(d.uid);
    if (!r) return;
    if (d.mode === 'move') {
      const p = frac(e);
      let dx = p[0] - d.start[0], dy = p[1] - d.start[1];
      if (flip) { dx = -dx; dy = -dy; }
      if (Math.abs(dx) + Math.abs(dy) > 0.002) d.moved = true;
      r.corners = moveCorners(d.orig, dx, dy);
    } else if (d.mode === 'corner') {
      const c = r.corners.map((p) => [...p]) as Corners;
      c[d.k] = orient(frac(e), flip);
      r.corners = c;
    } else if (d.mode === 'rotate') {
      const b = frame!.getBoundingClientRect();
      const a = Math.atan2(e.clientY - b.top - d.c[1], e.clientX - b.left - d.c[0]);
      let deg = ((a - d.a0) * 180) / Math.PI;
      if (e.shiftKey) deg = Math.round(deg / 15) * 15;
      const c = rotateCorners(d.orig, deg, fw / fh);
      if (c.every(([x, y]) => x >= 0 && x <= 1 && y >= 0 && y <= 1)) r.corners = c;
    }
    regionsChanged();
  }

  function up() {
    const d = drag;
    drag = null;
    if (d?.mode !== 'draw' || !kind) return;
    const [x0, y0] = d.start, [x1, y1] = d.cur;
    if (Math.abs(x1 - x0) < 0.03 || Math.abs(y1 - y0) < 0.03) return; // a click on the glass: deselect only
    // Drawn in display coordinates; corner 0 is the top-left the user sees (that is "up" for the result).
    const corners = rectCorners(x0, y0, x1, y1).map((p) => orient(p, flip)) as Corners;
    const r: EditRegion = { uid: newUid(), kind, corners, angle: 0, confidence: 1 };
    if (kind === 'document') app.regions = [...app.regions.filter((x) => x.kind !== 'document'), r];
    else app.regions = [...app.regions, r];
    app.selRegion = r.uid;
    regionsChanged();
  }

  function remove(uid: number) {
    app.regions = app.regions.filter((r) => r.uid !== uid);
    if (app.selRegion === uid) app.selRegion = null;
    regionsChanged();
  }

  // Keyboard: arrows move the focused region / corner (Shift = more), Q/E rotate, Delete removes.
  function regionKey(e: KeyboardEvent, r: EditRegion, k: number | null = null) {
    const step = e.shiftKey ? 0.03 : 0.004;
    const d = ({ ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] } as Record<string, number[]>)[e.key];
    if (d) {
      const dx = (flip ? -d[0] : d[0]) * step, dy = (flip ? -d[1] : d[1]) * step;
      if (k === null) r.corners = moveCorners(r.corners, dx, dy);
      else {
        const c = r.corners.map((p) => [...p]) as Corners;
        c[k] = [clamp01(c[k][0] + dx), clamp01(c[k][1] + dy)];
        r.corners = c;
      }
    } else if (e.key === 'q' || e.key === 'e' || e.key === 'Q' || e.key === 'E') {
      const deg = (e.key.toLowerCase() === 'q' ? -1 : 1) * (e.shiftKey ? 15 : 1);
      const c = rotateCorners(r.corners, deg, fw / fh);
      if (c.every(([x, y]) => x >= 0 && x <= 1 && y >= 0 && y <= 1)) r.corners = c;
    } else if (e.key === 'Delete' || e.key === 'Backspace') {
      remove(r.uid);
    } else if (e.key === 'Escape') {
      app.selRegion = null;
      (e.currentTarget as SVGElement).blur();
    } else return;
    e.preventDefault();
    e.stopPropagation();
    regionsChanged();
  }

  // ---- geometry for handles ----
  function topEdge(c: Corners): { mid: Point; handle: Point } {
    const p = c.map(px);
    let best = 0, by = Infinity;
    for (let i = 0; i < 4; i++) {
      const my = (p[i][1] + p[(i + 1) % 4][1]) / 2;
      if (my < by) { by = my; best = i; }
    }
    const a = p[best], b = p[(best + 1) % 4];
    const mid: Point = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
    const cc = c.map(px).reduce((s, q) => [s[0] + q[0] / 4, s[1] + q[1] / 4], [0, 0]);
    const nx = mid[0] - cc[0], ny = mid[1] - cc[1];
    const n = Math.hypot(nx, ny) || 1;
    let handle: Point = [mid[0] + (nx / n) * 26, mid[1] + (ny / n) * 26];
    // no room above (item at the top of the glass): put the handle just inside the edge
    if (handle[1] < 14 || handle[0] < 14 || handle[0] > fw - 14) handle = [mid[0] - (nx / n) * 26, mid[1] - (ny / n) * 26];
    return { mid, handle };
  }
  function topRight(c: Corners): Point {
    const p = c.map(px);
    return p.reduce((m, q) => (q[0] - q[1] > m[0] - m[1] ? q : m));
  }
  const cm = (mm: number) => (mm / 10).toFixed(mm < 100 ? 1 : 0);
  /** a label position inside the frame (items lying at the bed's edge have their centre near it) */
  const inside = (p: Point, m = 18): Point => [Math.min(fw - m, Math.max(m, p[0])), Math.min(fh - m, Math.max(m, p[1]))];

  // ---- progress / time left ----
  let now = $state(performance.now());
  $effect(() => {
    if (!scanning) return;
    const iv = setInterval(() => (now = performance.now()), 500);
    return () => clearInterval(iv);
  });
  // The measured rate once rows came in for a while (also for a job restored mid-way after a
  // reload); before that the model estimate for the job's area and dpi.
  const starting = $derived(!!job && job.state === 'scanning' && job.progress <= 0);
  const timeLeft = $derived.by(() => {
    if (!job || job.state !== 'scanning') return null;
    const r = app.jobRate;
    if (r && job.progress - r.p >= 0.05) {
      const el = (now - r.t) / 1000;
      return Math.max(0, (el * (1 - job.progress)) / (job.progress - r.p));
    }
    const est = estimate(job.area, job.kind === 'preview' ? 75 : job.dpi, bed).seconds;
    if (!r) return Math.max(1, est - (now - app.jobStarted) / 1000); // warming up
    return Math.max(1, (est - 3) * (1 - job.progress) - (now - r.t) / 1000);
  });
  const area = $derived(job?.area ?? [0, 0, 1, 1]);
  const prog = $derived(job ? (job.state === 'scanning' ? job.progress : 1) : 0);

  // Live image: cache-busted URL from the job event; keep the last one loaded to avoid flicker.
  let liveSrc = $state<string | null>(null);
  let liveRows = $state(0); // fraction of the area's height the loaded live image covers
  $effect(() => {
    const src = job?.live;
    if (!src || !showLive) return;
    const a = area;
    const im = new Image();
    im.onload = () => {
      liveSrc = src;
      const aw = (a[2] - a[0]) * bed[0], ah = (a[3] - a[1]) * bed[1];
      if (im.naturalWidth && ah > 0) liveRows = Math.min(1, ((im.naturalHeight / im.naturalWidth) * aw) / ah);
    };
    im.src = src;
  });
  $effect(() => {
    if (!job) liveSrc = null;
  });
  $effect(() => {
    void job?.job;
    liveSrc = null;
    liveRows = 0;
  });
  // the light bar sits on the edge of the image shown (it may lag the reported progress a bit)
  const barAt = $derived(liveSrc && liveRows > 0 ? liveRows : prog);

  // The hint pill goes to the top of the glass, or to the bottom when a region lies under it.
  const hintBottom = $derived.by(() => {
    if (!fh) return false;
    const band = 44 / fh;
    const ys = shown.map((r) => r.corners.map((p) => orient(p, flip)[1]));
    const top = ys.some((y) => Math.min(...y) < band);
    const bottom = ys.some((y) => Math.max(...y) > 1 - band);
    return top && !bottom;
  });

  const hint = $derived.by(() => {
    if (!app.preview || scanning) return '';
    if (app.preset === 'raw') return t('bed.hintRaw');
    if (app.preset === 'document') return shown.length ? t('bed.hintDocument') : t('bed.hintDocumentNone');
    if (shown.length === 1) return t('bed.hintPhoto');
    return shown.length ? t('bed.hintPhotos', { n: shown.length }) : t('bed.hintPhotosNone');
  });
</script>

<div class="bedwrap">
  {#if !app.online}
    <div class="empty"><span class="spinner"></span><h3>{t('status.connecting')}</h3></div>
  {:else if !app.status?.scanner.connected}
    <div class="empty">
      <div class="glyph"><Icon name="usb" size={34} stroke={1.4} /></div>
      <h3>{t('bed.noScanner.title')}</h3>
      <p>{t('bed.noScanner.body')}</p>
      {#if app.status?.scanner.message}<p class="why mono">{app.status.scanner.message}</p>{/if}
    </div>
  {:else if !app.preview && !showLive}
    <div class="empty">
      <ScannerArt />
      <h3>{t('bed.empty.title')}</h3>
      <p>{t('bed.empty.body')}</p>
      <button class="btn primary lg" onclick={() => preview()} disabled={!scannerReady() || busy()}>
        <Icon name="eye" size={18} />{t('scan.preview')}<kbd>P</kbd>
      </button>
    </div>
  {:else}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="frame"
      class:editable
      class:drawing={drag?.mode === 'draw'}
      style:--ar={ar}
      bind:this={frame}
      bind:clientWidth={fw}
      bind:clientHeight={fh}
      onpointerdown={startDraw}
      onpointermove={move}
      onpointerup={up}
      onpointercancel={() => (drag = null)}
    >
      <div class="glass"></div>
      {#if app.preview}
        <img class="pv" class:flip class:dim={scanning} src={app.preview.image} alt={t('bed.previewAlt')} draggable="false" />
      {/if}

      {#if showLive && job}
        <div class="scanlayer" class:flip aria-hidden="true">
          <div
            class="area"
            class:whole={job.kind === 'preview'}
            style:left="{area[0] * 100}%"
            style:top="{area[1] * 100}%"
            style:width="{(area[2] - area[0]) * 100}%"
            style:height="{(area[3] - area[1]) * 100}%"
          >
            <!-- live.jpg holds only the rows scanned so far and spans the area's width: at
                 width 100 % its own aspect ratio makes it grow down the area as rows arrive -->
            {#if liveSrc}<img src={liveSrc} alt="" draggable="false" />{/if}
          </div>
          {#if job.state === 'scanning'}
            <div class="lightbar" class:idle={starting} style:top="{(area[1] + barAt * (area[3] - area[1])) * 100}%"></div>
          {/if}
        </div>
      {/if}

      {#if app.preset === 'raw' && app.preview && !scanning}
        <div class="whole-glass"><span>{t('bed.wholeGlass')}</span></div>
      {/if}

      {#if fw > 0 && !previewing}
        <svg class="overlay" class:busy={scanning} width={fw} height={fh} role="group" aria-label={t('bed.regions')}>
          {#each shown as r, i (r.uid)}
            {@const sel = app.selRegion === r.uid && editable}
            {@const c = inside(px(centroid(r.corners)))}
            {@const [wmm, hmm] = sizeMm(r.corners, bed)}
            <g class="region {r.kind}" class:sel class:done={app.scanned}>
              <polygon
                points={pts(r.corners)}
                class="shape"
                role="button"
                tabindex={editable ? 0 : -1}
                aria-label={r.kind === 'photo' ? t('bed.photoN', { n: i + 1 }) : presetName('document')}
                aria-pressed={sel}
                onpointerdown={(e) => startMove(e, r)}
                onfocus={() => (app.selRegion = r.uid)}
                onkeydown={(e) => regionKey(e, r)}
              />
              {#if r.kind === 'photo'}
                <g class="num" transform="translate({c[0]} {c[1]})">
                  <circle r="15" />
                  {#if app.scanned}
                    <path d="M-6 0l4 4 8-8" class="tick" />
                  {:else}
                    <text dy="5">{i + 1}</text>
                  {/if}
                </g>
              {:else}
                <g class="doclabel" transform="translate({c[0]} {c[1]})">
                  <rect x="-44" y="-13" width="88" height="26" rx="13" />
                  <text dy="4.5">{presetName('document')}</text>
                </g>
              {/if}
              {#if sel}
                <text class="size" x={c[0]} y={c[1] + (r.kind === 'photo' ? 34 : 32)}>{cm(wmm)} × {cm(hmm)} cm</text>
                {@const te = topEdge(r.corners)}
                <line x1={te.mid[0]} y1={te.mid[1]} x2={te.handle[0]} y2={te.handle[1]} class="stem" />
                <!-- svelte-ignore a11y_no_static_element_interactions -->
                <g class="rot" transform="translate({te.handle[0]} {te.handle[1]})" onpointerdown={(e) => startRotate(e, r)}>
                  <circle r="11" />
                  <path d="M-4.5 -1.5a5 5 0 1 0 1.5-3.2 M-3 -5.5v3h3" />
                </g>
                {#each r.corners as p, k}
                  {@const q = px(p)}
                  <circle
                    cx={q[0]}
                    cy={q[1]}
                    r="9"
                    class="handle"
                    class:active={drag?.mode === 'corner' && drag.k === k}
                    role="slider"
                    tabindex="0"
                    aria-label={t('bed.corner', { n: k + 1 })}
                    aria-valuenow={Math.round(p[0] * 100)}
                    aria-valuetext="{Math.round(p[0] * 100)}%, {Math.round(p[1] * 100)}%"
                    onpointerdown={(e) => startCorner(e, r, k)}
                    onkeydown={(e) => regionKey(e, r, k)}
                  />
                {/each}
                {@const tr = topRight(r.corners)}
                {@const dp = inside([tr[0] + 14, tr[1] - 14], 13)}
                <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
                <g class="del" transform="translate({dp[0]} {dp[1]})" onpointerdown={(e) => { e.stopPropagation(); remove(r.uid); }}>
                  <title>{t('bed.removeRegion')}</title>
                  <circle r="11" />
                  <path d="M-4 -4l8 8 M4 -4l-8 8" />
                </g>
              {:else}
                {#each r.corners as p}
                  {@const q = px(p)}
                  <circle cx={q[0]} cy={q[1]} r="3.5" class="tick-dot" />
                {/each}
              {/if}
            </g>
          {/each}
          {#if drag?.mode === 'draw'}
            {@const a = drag.start}
            {@const b = drag.cur}
            <rect
              class="drawing-rect"
              x={Math.min(a[0], b[0]) * fw}
              y={Math.min(a[1], b[1]) * fh}
              width={Math.abs(b[0] - a[0]) * fw}
              height={Math.abs(b[1] - a[1]) * fh}
            />
          {/if}
        </svg>
      {/if}

      {#if hint}
        <div class="hint" class:ok={app.scanned} class:bottom={hintBottom} class:hide={!!drag}>
          {#if app.scanned}
            <Icon name="check" size={14} />{t('bed.scanned')}
          {:else}
            <Icon name={app.preset === 'raw' ? 'glass' : 'hand'} size={14} />
            <!-- parts after the second are dropped on narrow screens -->
            <span class="htext">{#each hint.split(' · ') as part, i}<span class:extra={i >= 2}>{i ? ' · ' : ''}{part}</span>{/each}</span>
          {/if}
        </div>
      {/if}

      {#if scanning && job}
        <!-- under orientation 180 the scan grows from the user's bottom: keep the HUD out of its way -->
        <div class="hud" class:top={flip} role="status">
          <div class="hud-top">
            {#if job.state === 'processing'}
              <span class="spin"></span><strong>{t('status.processing')}</strong>
            {:else}
              <span class="pulse"></span>
              <strong>{job.kind === 'preview' ? t('status.previewing') : t('status.scanning')}</strong>
              <span class="muted">{job.kind === 'preview' ? 75 : job.dpi} dpi</span>
            {/if}
            <span class="grow"></span>
            {#if starting}
              <span class="muted">{t('status.starting')}</span>
            {:else if job.state === 'scanning'}
              <span class="mono">{Math.round(job.progress * 100)}%</span>
              {#if timeLeft !== null}<span class="muted">· {t('scan.left', { t: fmtDuration(timeLeft) })}</span>{/if}
            {/if}
            <button class="btn sm ghost danger" onclick={cancelScan} disabled={job.state !== 'scanning'}>
              <Icon name="stop" size={14} />{t('common.cancel')}<kbd>Esc</kbd>
            </button>
          </div>
          <div class="track" class:indet={starting}><div class="fill" style:width="{prog * 100}%"></div></div>
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .bedwrap {
    position: relative;
    flex: 1;
    min-height: 0;
    container-type: size;
    display: grid;
    place-items: center;
    border-radius: var(--radius-lg);
    background:
      radial-gradient(ellipse at center, color-mix(in srgb, var(--bg-elev-2) 80%, transparent), transparent 75%),
      var(--bg);
    border: 1px solid var(--line);
    padding: 18px;
    overflow: hidden;
  }
  .frame {
    position: relative;
    height: min(100cqh - 36px, (100cqw - 36px) / var(--ar));
    aspect-ratio: var(--ar);
    border-radius: 6px;
    box-shadow: 0 0 0 1px var(--line-strong), 0 18px 50px rgba(0, 0, 0, 0.35);
    overflow: hidden;
    user-select: none;
    touch-action: none;
  }
  .frame.editable { cursor: crosshair; }
  .glass { position: absolute; inset: 0; background: var(--glass); }
  .pv, .scanlayer { position: absolute; inset: 0; width: 100%; height: 100%; }
  .pv { object-fit: fill; transition: filter 0.3s, opacity 0.3s; }
  .pv.dim { filter: saturate(0.4) brightness(0.55); }
  .flip { transform: rotate(180deg); }
  .scanlayer { pointer-events: none; }
  .area { position: absolute; overflow: hidden; outline: 1px dashed color-mix(in srgb, var(--accent) 60%, transparent); }
  .area.whole { outline: none; }
  .area img { display: block; width: 100%; height: auto; }
  .lightbar {
    position: absolute;
    left: -2%;
    right: -2%;
    height: 3px;
    margin-top: -1.5px;
    background: var(--accent-strong);
    box-shadow: 0 0 12px 4px color-mix(in srgb, var(--accent) 70%, transparent), 0 0 40px 14px color-mix(in srgb, var(--accent) 30%, transparent);
    transition: top 0.5s linear;
  }
  .whole-glass {
    position: absolute;
    inset: 6px;
    border: 2px dashed color-mix(in srgb, var(--accent) 80%, transparent);
    border-radius: 4px;
    display: grid;
    place-items: center;
    pointer-events: none;
  }
  .whole-glass span {
    background: rgba(8, 10, 14, 0.72);
    color: #fff;
    padding: 5px 12px;
    border-radius: 999px;
    font-weight: 600;
    font-size: 13px;
  }

  /* regions */
  .overlay { position: absolute; inset: 0; overflow: visible; }
  .overlay.busy { pointer-events: none; opacity: 0.55; }
  .shape {
    fill: color-mix(in srgb, var(--accent) 10%, transparent);
    stroke: var(--accent);
    stroke-width: 2;
    cursor: move;
    transition: fill 0.15s;
    outline: none;
  }
  .document .shape { stroke-dasharray: 8 5; fill: color-mix(in srgb, var(--accent) 6%, transparent); }
  .region:hover .shape { fill: color-mix(in srgb, var(--accent) 18%, transparent); }
  .sel .shape { stroke-width: 2.5; fill: color-mix(in srgb, var(--accent) 16%, transparent); }
  .shape:focus-visible { stroke: #fff; stroke-width: 3; }
  .done .shape { stroke: var(--ok); fill: color-mix(in srgb, var(--ok) 10%, transparent); }
  .num { pointer-events: none; }
  .num circle { fill: rgba(8, 10, 14, 0.78); stroke: var(--accent); stroke-width: 2; }
  .done .num circle { stroke: var(--ok); }
  .num text, .doclabel text { fill: #fff; font-weight: 700; font-size: 14px; text-anchor: middle; font-family: var(--font); }
  .tick { fill: none; stroke: var(--ok); stroke-width: 2.5; stroke-linecap: round; stroke-linejoin: round; }
  .doclabel { pointer-events: none; }
  .doclabel rect { fill: rgba(8, 10, 14, 0.78); stroke: var(--accent); stroke-width: 1.5; }
  .doclabel text { font-size: 12px; font-weight: 600; }
  .size {
    fill: #fff; font-size: 12px; font-weight: 600; text-anchor: middle; font-family: var(--font);
    font-variant-numeric: tabular-nums; letter-spacing: 0.01em;
    paint-order: stroke; stroke: rgba(8, 10, 14, 0.72); stroke-width: 3px; stroke-linejoin: round; pointer-events: none;
  }
  .tick-dot { fill: var(--accent); pointer-events: none; }
  .handle {
    fill: #fff;
    stroke: var(--accent);
    stroke-width: 2.5;
    cursor: grab;
    transition: r 0.12s;
    outline: none;
  }
  .handle:hover, .handle.active, .handle:focus-visible { r: 12; }
  .handle:focus-visible { stroke: var(--text); }
  .stem { stroke: var(--accent); stroke-width: 1.5; pointer-events: none; }
  .rot { cursor: grab; }
  .rot circle { fill: var(--accent); stroke: #fff; stroke-width: 1.5; }
  .rot path, .del path { fill: none; stroke: var(--accent-ink); stroke-width: 1.8; stroke-linecap: round; }
  .del { cursor: pointer; }
  .del circle { fill: var(--danger); stroke: #fff; stroke-width: 1.5; }
  .del path { stroke: #fff; }
  .drawing-rect { fill: color-mix(in srgb, var(--accent) 14%, transparent); stroke: var(--accent); stroke-width: 2; stroke-dasharray: 6 4; }

  .hint {
    position: absolute;
    top: 10px;
    left: 50%;
    transform: translateX(-50%);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: calc(100% - 20px);
    padding: 5px 12px;
    border-radius: 999px;
    background: rgba(8, 10, 14, 0.74);
    color: #e9ecf2;
    font-size: 12.5px;
    font-weight: 500;
    backdrop-filter: blur(8px);
    pointer-events: none;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    animation: pop 0.25s var(--ease);
  }
  .hint.bottom { top: auto; bottom: 10px; }
  .htext { overflow: hidden; text-overflow: ellipsis; }
  .hint.hide { opacity: 0; transition: opacity 0.15s; }
  .hint :global(svg) { color: var(--accent-strong); flex: none; }
  .hint.ok :global(svg) { color: var(--ok); }

  .hud {
    position: absolute;
    left: 50%;
    bottom: 14px;
    transform: translateX(-50%);
    width: min(440px, calc(100% - 24px));
    padding: 10px 12px 12px;
    border-radius: var(--radius);
    background: rgba(10, 12, 16, 0.82);
    color: #e9ecf2;
    backdrop-filter: blur(10px);
    box-shadow: var(--shadow);
    display: grid;
    gap: 8px;
    animation: pop 0.25s var(--ease);
    cursor: default;
  }
  .hud.top { bottom: auto; top: 14px; }
  .hud .muted { color: #aab3c4; }
  .hud-top { display: flex; align-items: center; gap: 8px; font-size: 13px; white-space: nowrap; }
  .hud .grow { flex: 1; }
  .hud .mono { font-size: 13px; font-variant-numeric: tabular-nums; }
  .hud .btn.danger { color: #ff8a8a; }
  .hud kbd { background: transparent; color: inherit; border-color: rgba(255, 255, 255, 0.2); font-size: 10px; padding: 0 4px; }
  .pulse { width: 9px; height: 9px; border-radius: 50%; background: var(--accent); box-shadow: 0 0 0 0 var(--accent); animation: pulse 1.4s infinite; }
  @keyframes pulse { 70% { box-shadow: 0 0 0 8px transparent; } 100% { box-shadow: 0 0 0 0 transparent; } }
  .track { height: 4px; border-radius: 2px; background: rgba(255, 255, 255, 0.12); overflow: hidden; }
  .fill { height: 100%; background: var(--accent); border-radius: 2px; transition: width 0.3s linear; }
  .track.indet .fill { width: 30% !important; animation: indet 1.3s var(--ease) infinite; }
  @keyframes indet { from { transform: translateX(-100%); } to { transform: translateX(340%); } }
  .lightbar.idle { animation: breathe 1.6s ease-in-out infinite; }
  @keyframes breathe { 50% { opacity: 0.35; } }

  .empty {
    display: grid;
    justify-items: center;
    text-align: center;
    gap: 6px;
    padding: 24px;
    max-width: 420px;
    animation: pop 0.3s var(--ease);
  }
  .empty h3 { margin: 14px 0 0; font-size: 18px; }
  .empty p { margin: 0 0 14px; color: var(--text-dim); }
  .empty .why { margin-top: -6px; font-size: 12px; color: var(--text-faint); padding: 4px 10px; border-radius: 6px; background: var(--bg-elev-2); }
  .btn.lg { height: 44px; padding: 0 20px; font-size: 15px; border-radius: 10px; }
  .btn.lg kbd { background: transparent; color: inherit; border-color: color-mix(in srgb, var(--accent-ink) 30%, transparent); }
  .glyph {
    width: 72px; height: 72px; border-radius: 22px; display: grid; place-items: center;
    background: var(--bg-elev-2); border: 1px solid var(--line); color: var(--text-dim);
  }
  .spinner {
    width: 28px; height: 28px; border-radius: 50%;
    border: 3px solid var(--line-strong); border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
  }
  @media (max-width: 760px) {
    .bedwrap { padding: 10px; border-radius: var(--radius); }
    .frame { height: min(100cqh - 20px, (100cqw - 20px) / var(--ar)); }
    .hint { font-size: 11.5px; top: 6px; }
    .hint.bottom { top: auto; bottom: 6px; }
    .hint .extra { display: none; }
  }
</style>
