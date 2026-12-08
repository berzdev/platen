#!/usr/bin/env node
// platen mock daemon: implements docs/api.md in memory so the web UI can be developed without a
// scanner. Zero dependencies. Run: `npm run mock` (port 8480, override with PORT). Serves web/dist too.
//
// Simulation:
//   - a CanoScan LiDE 400 (values from docs/api.md), orientation 180 like the real device
//   - the glass holds a "scene": photos with white borders, a sticky note, or a letter. The scene
//     is drawn as the user sees it and rotated by 180° into scanner coordinates, like the real image.
//     After every scan the next scene is "put on the glass".
//   - a stored preview of the first scene exists at start (MOCK_NO_PREVIEW=1: none) and is replayed
//     to every new SSE client right after `status`, like platend
//   - preview: a job (real LiDE 400 time / MOCK_SPEEDUP, default 4 → 3 s) with a growing
//     /api/live.jpg (only the rows scanned so far), then a `preview` event with detected regions
//   - scan: progress at the real LiDE 400 speed / MOCK_SPEEDUP, growing live image of job.area,
//     then one item per region in `processing`, `ready` ~1 s later; some get warnings ("cut",
//     "small"), every 9th item fails on its first run so the error state can be seen
//   - export: a job that ticks to 100 % in ~3 s; the download is a tiny dummy PDF / empty ZIP
//   - all images are SVG (sent as image/svg+xml whatever the extension)
//   - status.job carries the running job (a reloaded page restores the scan display)
//   - documents: `corners` null, `detected_corners` = the paper the "worker" found
//   - PUT /api/settings: 400 on unknown keys, nested objects merged (like platend)
//   - hardware buttons (5, labelled like the LiDE 400): keys 1–5 in this terminal, or
//     curl -X POST localhost:8480/mock/button/1
//     MOCK_BUTTONS=1 presses a random button every ~45 s (every ~20 s while the UI is in learn mode,
//     i.e. while all buttons are mapped to "none")
//   - unplug / plug the scanner:  curl -X POST localhost:8480/mock/unplug  (and /mock/plug), or key u

import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const PORT = Number(process.env.PORT ?? 8480);
const DIST = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../dist');
const BED_MM = [216.1, 297.0];
const W = 640, H = 880; // preview size at 75 dpi (≈ 638 × 877)
// what the LiDE 400 prints next to its five buttons (status.scanner.button_labels)
const BUTTON_LABELS = { 1: 'PDF', 2: 'AUTO SCAN', 3: 'COPY', 4: 'SEND', 5: 'FINISH' };

// ---------------------------------------------------------------- state

const rid = () => Math.random().toString(36).slice(2, 10);
const now = () => new Date().toISOString();

const state = {
  connected: true,
  active: null,
  settings: {
    orientation: 180,
    auto_preview: true,
    presets: { document: { dpi: 300, color: 'color' }, photos: { dpi: 600, color: 'color' }, raw: { dpi: 300, color: 'color' } },
    buttons: { 1: 'document', 2: 'photos' },
  },
  projects: new Map(), // id -> { …project, items: [] }
  shots: new Map(), // id -> { id, project, area, scene, dpi }
  exports: new Map(),
  job: null, // running scan job (internal, with _fields)
  preview: null, // last preview event payload
  previewRev: 0,
  liveRev: 0,
  scene: 0,
  itemCounter: 0,
};

function status() {
  return {
    version: '0.1.0-mock',
    scanner: state.connected
      ? {
          connected: true, busy: !!state.job, id: 'pixma:04A91912_123456', vendor: 'CANON', model: 'CanoScan LiDE 400',
          kind: 'multi-function peripheral', resolutions: [75, 150, 300, 600, 1200, 2400, 4800], modes: ['color', 'gray'],
          bed_mm: BED_MM, buttons: 5, button_labels: BUTTON_LABELS, message: null, sane_version: '1.2.1',
        }
      : {
          connected: false, busy: false, id: null, vendor: null, model: null, kind: null, resolutions: [], modes: [],
          bed_mm: BED_MM, buttons: 0, button_labels: {}, message: 'no scanner found', sane_version: '1.2.1',
        },
    worker: { available: true, ocr: true, ocr_languages: ['deu', 'eng', 'fra'] },
    active_project: state.active,
    storage: { path: '/tmp/platen-mock', free_bytes: 84e9, volatile: false },
    settings: state.settings,
    job: state.job ? pub(state.job) : null,
  };
}

const pub = (o) => Object.fromEntries(Object.entries(o).filter(([k]) => !k.startsWith('_')));

function summary(p) {
  const first = p.items.find((x) => x.thumb);
  return {
    id: p.id, name: p.name, created: p.created, updated: p.updated, preset: p.preset,
    item_count: p.items.length, cover: first?.thumb ?? null,
  };
}
const full = (p) => ({ id: p.id, name: p.name, created: p.created, updated: p.updated, preset: p.preset, items: p.items.map(pub) });

function touch(p) {
  p.updated = now();
  broadcast('project', summary(p));
}

// ---------------------------------------------------------------- SSE

const clients = new Set();
function broadcast(event, data) {
  const msg = `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
  for (const res of clients) res.write(msg);
}
setInterval(() => { for (const res of clients) res.write(': ping\n\n'); }, 15000);

// ---------------------------------------------------------------- scenes (what lies on the glass)
// Coordinates in preview pixels as the USER sees the glass (W × H). Photos: centre, size, angle, art.

const SCENES = [
  {
    layout: 'photos',
    photos: [
      { cx: 212, cy: 168, w: 352, h: 246, a: -3.5, art: 0 },
      { cx: 508, cy: 318, w: 224, h: 318, a: 4, art: 1 },
      { cx: 222, cy: 492, w: 336, h: 232, a: 5.5, art: 2 },
      { cx: 498, cy: 668, w: 204, h: 204, a: -7, art: 3 },
    ],
    note: { cx: 148, cy: 762, a: -9, text: ['Summer', '’98 ♥'] },
  },
  {
    layout: 'document',
    doc: { cx: 322, cy: 446, w: 598, h: 832, a: 0.8 },
  },
  {
    layout: 'photos',
    photos: [
      { cx: 175, cy: 150, w: 300, h: 210, a: 2, art: 4 },
      { cx: 470, cy: 200, w: 300, h: 210, a: -4, art: 2, cut: true },
      { cx: 250, cy: 520, w: 210, h: 300, a: -2.5, art: 1 },
      { cx: 520, cy: 790, w: 60, h: 44, a: 12, art: 3 },
    ],
  },
];
// The "cut" photo touches the right edge of the glass.
SCENES[2].photos[1].cx = 488;

// ---- art: small vector "photographs" ----
const ARTS = [
  // sunset at the sea
  (w, h) => `<defs><linearGradient id="s0" x2="0" y2="1"><stop offset="0" stop-color="#ff7e5f"/><stop offset=".6" stop-color="#feb47b"/><stop offset="1" stop-color="#ffd8a8"/></linearGradient></defs>
<rect width="${w}" height="${h}" fill="url(#s0)"/><circle cx="${w * 0.62}" cy="${h * 0.56}" r="${h * 0.13}" fill="#fff3c4"/>
<rect y="${h * 0.6}" width="${w}" height="${h * 0.4}" fill="#2d5f8b"/><rect y="${h * 0.6}" width="${w}" height="${h * 0.03}" fill="#f6c28b" opacity=".6"/>
<path d="M0 ${h * 0.86} Q${w * 0.3} ${h * 0.78} ${w * 0.62} ${h * 0.88} T${w} ${h * 0.84} V${h} H0z" fill="#e8c99a"/>
<path d="M${w * 0.14} ${h * 0.86} l${w * 0.02} -${h * 0.3} l${w * 0.012} 0 l-${w * 0.006} ${h * 0.3}z" fill="#3b2a20"/><path d="M${w * 0.16} ${h * 0.57} q-${w * 0.09} -${h * 0.02} -${w * 0.12} ${h * 0.06} M${w * 0.16} ${h * 0.57} q${w * 0.08} -${h * 0.05} ${w * 0.13} ${h * 0.03} M${w * 0.16} ${h * 0.57} q-${w * 0.02} -${h * 0.08} -${w * 0.08} -${h * 0.1}" stroke="#2f3b22" stroke-width="${h * 0.025}" fill="none" stroke-linecap="round"/>`,
  // alpine meadow (portrait)
  (w, h) => `<defs><linearGradient id="s1" x2="0" y2="1"><stop offset="0" stop-color="#6fb1fc"/><stop offset="1" stop-color="#d9ecff"/></linearGradient></defs>
<rect width="${w}" height="${h}" fill="url(#s1)"/><path d="M0 ${h * 0.55} L${w * 0.35} ${h * 0.22} L${w * 0.55} ${h * 0.42} L${w * 0.78} ${h * 0.18} L${w} ${h * 0.4} V${h} H0z" fill="#7d8a99"/>
<path d="M${w * 0.27} ${h * 0.3} L${w * 0.35} ${h * 0.22} L${w * 0.43} ${h * 0.3} L${w * 0.38} ${h * 0.28} L${w * 0.35} ${h * 0.31}z M${w * 0.7} ${h * 0.26} L${w * 0.78} ${h * 0.18} L${w * 0.87} ${h * 0.27} L${w * 0.8} ${h * 0.25}z" fill="#fff"/>
<path d="M0 ${h * 0.62} Q${w * 0.5} ${h * 0.52} ${w} ${h * 0.64} V${h} H0z" fill="#5c9e3f"/><path d="M0 ${h * 0.78} Q${w * 0.5} ${h * 0.68} ${w} ${h * 0.8} V${h} H0z" fill="#79b851"/>
${Array.from({ length: 14 }, (_, i) => `<circle cx="${((i * 37) % 100) / 100 * w}" cy="${h * (0.8 + ((i * 13) % 17) / 100)}" r="${w * 0.012}" fill="${['#fff', '#ffd23f', '#e85d75'][i % 3]}"/>`).join('')}
<path d="M${w * 0.15} ${h * 0.68} l${w * 0.06} -${h * 0.12} l${w * 0.06} ${h * 0.12}z M${w * 0.82} ${h * 0.7} l${w * 0.05} -${h * 0.1} l${w * 0.05} ${h * 0.1}z" fill="#2f5d2a"/>`,
  // forest lake
  (w, h) => `<defs><linearGradient id="s2" x2="0" y2="1"><stop offset="0" stop-color="#a6d8e8"/><stop offset="1" stop-color="#eaf6f2"/></linearGradient></defs>
<rect width="${w}" height="${h}" fill="url(#s2)"/><rect y="${h * 0.55}" width="${w}" height="${h * 0.45}" fill="#3f7d8c"/>
${Array.from({ length: 11 }, (_, i) => { const x = (i / 10) * w; const th = h * (0.25 + ((i * 7) % 5) / 30); return `<path d="M${x - w * 0.05} ${h * 0.56} L${x} ${h * 0.56 - th} L${x + w * 0.05} ${h * 0.56}z" fill="${i % 2 ? '#1f4d36' : '#2b6345'}"/><path d="M${x - w * 0.05} ${h * 0.56} L${x} ${h * 0.56 + th * 0.6} L${x + w * 0.05} ${h * 0.56}z" fill="#2b5a5a" opacity=".55"/>`; }).join('')}
<path d="M${w * 0.55} ${h * 0.78} h${w * 0.16} l-${w * 0.02} ${h * 0.04} h-${w * 0.12}z" fill="#c0392b"/><path d="M${w * 0.62} ${h * 0.78} v-${h * 0.12} l${w * 0.07} ${h * 0.1}z" fill="#f4f1e8"/>`,
  // balloon over fields (square)
  (w, h) => `<defs><linearGradient id="s3" x2="0" y2="1"><stop offset="0" stop-color="#89c4f4"/><stop offset="1" stop-color="#f0f7ff"/></linearGradient></defs>
<rect width="${w}" height="${h}" fill="url(#s3)"/><circle cx="${w * 0.22}" cy="${h * 0.2}" r="${w * 0.06}" fill="#fff" opacity=".9"/><circle cx="${w * 0.3}" cy="${h * 0.21}" r="${w * 0.08}" fill="#fff" opacity=".9"/>
<path d="M0 ${h * 0.7} Q${w * 0.4} ${h * 0.58} ${w} ${h * 0.68} V${h} H0z" fill="#9bc95b"/><path d="M0 ${h * 0.84} Q${w * 0.6} ${h * 0.72} ${w} ${h * 0.86} V${h} H0z" fill="#e3c65a"/>
<ellipse cx="${w * 0.62}" cy="${h * 0.34}" rx="${w * 0.13}" ry="${h * 0.16}" fill="#e74c3c"/><path d="M${w * 0.62} ${h * 0.18} v${h * 0.32}" stroke="#f9e79f" stroke-width="${w * 0.03}"/>
<path d="M${w * 0.55} ${h * 0.47} l${w * 0.04} ${h * 0.08} M${w * 0.69} ${h * 0.47} l-${w * 0.04} ${h * 0.08}" stroke="#5d4037" stroke-width="${w * 0.006}"/><rect x="${w * 0.59}" y="${h * 0.55}" width="${w * 0.06}" height="${h * 0.04}" fill="#8d6e63"/>`,
  // night city
  (w, h) => `<defs><linearGradient id="s4" x2="0" y2="1"><stop offset="0" stop-color="#141e3c"/><stop offset="1" stop-color="#3b3f74"/></linearGradient></defs>
<rect width="${w}" height="${h}" fill="url(#s4)"/><circle cx="${w * 0.8}" cy="${h * 0.2}" r="${h * 0.08}" fill="#fdf6d8"/>
${Array.from({ length: 9 }, (_, i) => { const bw = w / 9, bh = h * (0.3 + ((i * 11) % 7) / 18); return `<rect x="${i * bw}" y="${h - bh}" width="${bw * 0.92}" height="${bh}" fill="#1b2140"/>` + Array.from({ length: 6 }, (_, j) => `<rect x="${i * bw + bw * 0.2 + (j % 2) * bw * 0.35}" y="${h - bh + bh * 0.1 + Math.floor(j / 2) * bh * 0.2}" width="${bw * 0.2}" height="${bh * 0.08}" fill="${(i + j) % 3 ? '#f7d774' : '#2a3158'}"/>`).join(''); }).join('')}`,
];

/** A photo with its white border, upright, in a box w × h. */
function photo(art, w, h, uid) {
  const b = Math.min(w, h) * 0.045;
  return `<rect width="${w}" height="${h}" fill="#fcfbf7"/><rect x=".5" y=".5" width="${w - 1}" height="${h - 1}" fill="none" stroke="#000" stroke-opacity=".06"/>
<svg x="${b}" y="${b}" width="${w - 2 * b}" height="${h - 2 * b}" viewBox="0 0 ${w - 2 * b} ${h - 2 * b}">${ARTS[art % ARTS.length](w - 2 * b, h - 2 * b).replaceAll('id="s', `id="${uid}s`).replaceAll('url(#s', `url(#${uid}s`)}
<rect width="100%" height="100%" fill="#d9b98a" opacity=".12"/><rect width="100%" height="100%" fill="none" stroke="#000" stroke-opacity=".08"/></svg>`;
}

function letter(w, h, n = 1) {
  const lines = Array.from({ length: 24 }, (_, i) =>
    `<rect x="${w * 0.12}" y="${h * (0.36 + i * 0.022)}" width="${w * (0.55 + ((i * 37 + n * 11) % 22) / 100)}" height="${h * 0.006}" fill="#3a3f4a" opacity=".7"/>`).join('');
  return `<rect width="${w}" height="${h}" fill="#fdfdfb"/>
<rect x="${w * 0.12}" y="${h * 0.07}" width="${w * 0.06}" height="${w * 0.06}" rx="${w * 0.012}" fill="#2a7d8c"/>
<text x="${w * 0.2}" y="${h * 0.07 + w * 0.045}" font-family="sans-serif" font-weight="700" font-size="${w * 0.04}" fill="#1d2b36">Example Energy Co.</text>
<rect x="${w * 0.12}" y="${h * 0.16}" width="${w * 0.3}" height="${h * 0.007}" fill="#3a3f4a" opacity=".6"/>
<rect x="${w * 0.12}" y="${h * 0.175}" width="${w * 0.26}" height="${h * 0.007}" fill="#3a3f4a" opacity=".6"/>
<rect x="${w * 0.12}" y="${h * 0.19}" width="${w * 0.2}" height="${h * 0.007}" fill="#3a3f4a" opacity=".6"/>
<text x="${w * 0.12}" y="${h * 0.29}" font-family="sans-serif" font-weight="700" font-size="${w * 0.032}" fill="#1d2b36">Annual statement ${2026 - (n % 3)}</text>
${lines}
<rect x="${w * 0.55}" y="${h * 0.9}" width="${w * 0.3}" height="${h * 0.004}" fill="#3a3f4a" opacity=".5"/>
<text x="${w / 2}" y="${h * 0.965}" font-family="serif" font-size="${w * 0.022}" text-anchor="middle" fill="#666">— ${n} —</text>`;
}

/** The scene as the user sees it (W × H, display orientation). */
function sceneSvgBody(i) {
  const s = SCENES[i % SCENES.length];
  // The closed lid scans as a slightly warm off-white with fine texture, a soft falloff towards the
  // hinge and a few darker columns at the sensor ends (like the LiDE 400, see docs/processing.md).
  let out = `<defs>
<linearGradient id="lid" x2="0" y2="1"><stop offset="0" stop-color="#f3f2ee"/><stop offset=".55" stop-color="#efeee9"/><stop offset="1" stop-color="#e6e4de"/></linearGradient>
<radialGradient id="vig" cx=".5" cy=".45" r=".75"><stop offset=".7" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".07"/></radialGradient>
<linearGradient id="ends" x2="1"><stop offset="0" stop-color="#000" stop-opacity=".16"/><stop offset=".008" stop-color="#000" stop-opacity="0"/><stop offset=".992" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".2"/></linearGradient>
<filter id="grain" x="0" y="0" width="100%" height="100%"><feTurbulence type="fractalNoise" baseFrequency=".9" numOctaves="2" seed="7"/><feColorMatrix values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 0 .07 0"/></filter>
<filter id="sh" x="-15%" y="-15%" width="130%" height="135%"><feGaussianBlur in="SourceAlpha" stdDeviation="3.2"/><feOffset dx="1" dy="2.5"/><feComponentTransfer><feFuncA type="linear" slope=".26"/></feComponentTransfer><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>
<filter id="shn" x="-20%" y="-20%" width="140%" height="150%"><feGaussianBlur in="SourceAlpha" stdDeviation="2.2"/><feOffset dx="1.5" dy="3"/><feComponentTransfer><feFuncA type="linear" slope=".22"/></feComponentTransfer><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>
<linearGradient id="sheen" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".22"/><stop offset=".45" stop-color="#fff" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".05"/></linearGradient>
<linearGradient id="note" x2="0" y2="1"><stop offset="0" stop-color="#ffe56b"/><stop offset="1" stop-color="#ffdc4a"/></linearGradient>
</defs>
<rect width="${W}" height="${H}" fill="url(#lid)"/>
<rect width="${W}" height="${H}" filter="url(#grain)"/>
<rect width="${W}" height="${H}" fill="url(#vig)"/>`;
  if (s.doc) {
    const d = s.doc;
    out += `<g transform="translate(${d.cx} ${d.cy}) rotate(${d.a}) translate(${-d.w / 2} ${-d.h / 2})" filter="url(#sh)">${letter(d.w, d.h)}</g>`;
  }
  for (const [k, p] of (s.photos ?? []).entries()) {
    out += `<g transform="translate(${p.cx} ${p.cy}) rotate(${p.a}) translate(${-p.w / 2} ${-p.h / 2})" filter="url(#sh)">${photo(p.art, p.w, p.h, `p${k}`)}<rect width="${p.w}" height="${p.h}" fill="url(#sheen)"/></g>`;
  }
  if (s.note) {
    const n = s.note;
    const hand = `font-family="'Segoe Print','Bradley Hand','Marker Felt','Comic Sans MS','Noto Sans',sans-serif" font-style="italic" font-weight="600" font-size="23" text-anchor="middle" fill="#27348b"`;
    out += `<g transform="translate(${n.cx} ${n.cy}) rotate(${n.a})" filter="url(#shn)">
<path d="M-60 -60 H60 V48 Q58 60 44 60 H-60 Z" fill="url(#note)"/><rect x="-60" y="-60" width="120" height="20" fill="#000" opacity=".045"/>
<path d="M44 60 Q50 50 60 48 Q55 56 44 60 Z" fill="#e9c53a"/>
<text y="2" ${hand}>${n.text[0]}</text><text y="32" ${hand}>${n.text[1]}</text>
<path d="M-34 42 q30 -6 66 -1" stroke="#27348b" stroke-width="2" fill="none" stroke-linecap="round" opacity=".8"/></g>`;
  }
  return out + `<rect width="${W}" height="${H}" fill="url(#ends)"/>`;
}

/** Scanner image = user view turned by 180° (the LiDE sees the glass from the other side). */
const scannerScene = (i) => `<g transform="rotate(180 ${W / 2} ${H / 2})">${sceneSvgBody(i)}</g>`;

function previewSvg(i) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}">${scannerScene(i)}</svg>`;
}

/** The part [x0,y0,x1,y1] (scanner fractions) of scene i, `rows` of it (0..1) as an image ≤ maxW wide. */
function areaSvg(i, area, rows = 1, maxW = 1200) {
  const [x0, y0, x1, y1] = area;
  const vw = (x1 - x0) * W, vh = (y1 - y0) * H * rows;
  const ow = Math.min(maxW, Math.round(vw * 2.5)), oh = Math.max(1, Math.round((ow * vh) / vw));
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${ow}" height="${oh}" viewBox="${x0 * W} ${y0 * H} ${vw} ${vh}" preserveAspectRatio="none">${scannerScene(i)}</svg>`;
}

// ---- detected regions ----
function rectCornersUser(p) {
  const r = (p.a * Math.PI) / 180, c = Math.cos(r), s = Math.sin(r);
  return [[-1, -1], [1, -1], [1, 1], [-1, 1]].map(([sx, sy]) => {
    const dx = (sx * p.w) / 2, dy = (sy * p.h) / 2;
    return [p.cx + dx * c - dy * s, p.cy + dx * s + dy * c];
  });
}
/** user-view pixel corners -> scanner fractions (turned by 180°), clockwise from the item's top-left */
const toScanner = (pts) => pts.map(([x, y]) => [round(1 - Math.min(W, Math.max(0, x)) / W), round(1 - Math.min(H, Math.max(0, y)) / H)]);
const round = (v) => Math.round(v * 10000) / 10000;

function detect(i) {
  const s = SCENES[i % SCENES.length];
  if (s.doc) return { layout: 'document', regions: [{ kind: 'document', corners: toScanner(rectCornersUser(s.doc)), angle: s.doc.a, confidence: 0.97 }] };
  const regions = s.photos.map((p) => ({ kind: 'photo', corners: toScanner(rectCornersUser(p)), angle: p.a, confidence: 0.88 + (p.art % 3) * 0.04 }));
  return { layout: 'photos', regions };
}

// ---------------------------------------------------------------- geometry helpers

const bboxOf = (cs) => {
  const xs = cs.flat().map((p) => p[0]), ys = cs.flat().map((p) => p[1]);
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
};
const sizeMm = (c) => {
  const d = (a, b) => Math.hypot((a[0] - b[0]) * BED_MM[0], (a[1] - b[1]) * BED_MM[1]);
  return [(d(c[0], c[1]) + d(c[3], c[2])) / 2, (d(c[1], c[2]) + d(c[0], c[3])) / 2];
};
const centroid = (c) => [c.reduce((s, p) => s + p[0], 0) / 4, c.reduce((s, p) => s + p[1], 0) / 4];

/** Which scene photo a region (scanner fractions) shows: nearest centre. */
function artFor(scene, corners) {
  const s = SCENES[scene % SCENES.length];
  if (!s.photos) return 0;
  const [cx, cy] = centroid(corners);
  let best = s.photos[0], bd = Infinity;
  for (const p of s.photos) {
    const d = Math.hypot((1 - p.cx / W) - cx, (1 - p.cy / H) - cy);
    if (d < bd) { bd = d; best = p; }
  }
  return best.art;
}

// ---------------------------------------------------------------- items

function makeItem(p, shot, kind, corners, extra = {}) {
  const id = rid();
  return {
    id, shot: shot.id, kind, created: now(), state: 'processing', error: null,
    corners, detected_corners: null, rotation: 0, color: null, dpi: shot.dpi, width: 0, height: 0, warnings: [], rev: 0,
    image: null, thumb: null, raw: `/files/${p.id}/raw/${shot.id}.png`,
    _n: ++state.itemCounter, _preset: extra.preset ?? kind, ...extra,
  };
}

/** "worker": the paper inside a document shot, fractions of the shot (else a slightly inset quad). */
function detectPaper(shot) {
  const doc = SCENES[shot.scene % SCENES.length].doc;
  const [ax0, ay0, ax1, ay1] = shot.area;
  const q = doc ? toScanner(rectCornersUser(doc)) : [[0.03, 0.02], [0.97, 0.02], [0.97, 0.98], [0.03, 0.98]].map(([x, y]) => [ax0 + x * (ax1 - ax0), ay0 + y * (ay1 - ay0)]);
  return q.map(([x, y]) => [round(Math.min(1, Math.max(0, (x - ax0) / (ax1 - ax0)))), round(Math.min(1, Math.max(0, (y - ay0) / (ay1 - ay0))))]);
}

/** Result size in px for an item (before rotation). */
function itemSize(item, shot) {
  let mm;
  const c = item.corners ?? item.detected_corners;
  if (c) {
    const [ax0, ay0, ax1, ay1] = shot.area;
    const bedCorners = c.map(([x, y]) => [ax0 + x * (ax1 - ax0), ay0 + y * (ay1 - ay0)]);
    mm = sizeMm(bedCorners);
  } else mm = [(shot.area[2] - shot.area[0]) * BED_MM[0], (shot.area[3] - shot.area[1]) * BED_MM[1]];
  return mm.map((v) => Math.round((v / 25.4) * shot.dpi));
}

function warningsFor(item, shot) {
  if (!item.corners || item.kind !== 'photo') return [];
  const [ax0, ay0, ax1, ay1] = shot.area;
  const bed = item.corners.map(([x, y]) => [ax0 + x * (ax1 - ax0), ay0 + y * (ay1 - ay0)]);
  const w = [];
  if (bed.some(([x, y]) => x < 0.004 || y < 0.004 || x > 0.996 || y > 0.996)) w.push('cut');
  const [a, b] = sizeMm(bed);
  if (a * b < 30 * 30) w.push('small');
  return w;
}

function runProcessing(p, item, delay = 700 + Math.random() * 900) {
  item.state = 'processing';
  item.rev++;
  broadcast('item_updated', { project: p.id, item: pub(item) });
  setTimeout(() => {
    if (!p.items.includes(item)) return;
    const shot = state.shots.get(item.shot);
    if (item._n % 9 === 0 && item.rev === 1) {
      item.state = 'error';
      item.error = 'mock: could not find the edges of the photo';
    } else {
      item.detected_corners = item.kind === 'document' && !item.corners ? detectPaper(shot) : null;
      const [w, h] = itemSize(item, shot);
      const rot = item.rotation % 180 !== 0;
      const color = item.color ?? shot.color ?? 'color';
      item.state = 'ready';
      item.error = null;
      item.width = rot ? h : w;
      item.height = rot ? w : h;
      item.warnings = warningsFor(item, shot);
      item.image = `/files/${p.id}/items/${item.id}.${color === 'bw' ? 'png' : 'jpg'}?v=${item.rev}`;
      item.thumb = `/files/${p.id}/thumbs/${item.id}.jpg?v=${item.rev}`;
    }
    broadcast('item_updated', { project: p.id, item: pub(item) });
    if (p.items[0] === item) touch(p);
  }, delay);
}

const filters = `<filter id="gray"><feColorMatrix type="saturate" values="0"/></filter>
<filter id="bw"><feColorMatrix type="saturate" values="0"/><feComponentTransfer><feFuncR type="discrete" tableValues="0 1"/><feFuncG type="discrete" tableValues="0 1"/><feFuncB type="discrete" tableValues="0 1"/></feComponentTransfer></filter>
<filter id="original"><feColorMatrix type="matrix" values=".9 .12 .05 0 .03  .08 .85 .07 0 .03  .05 .1 .7 0 .05  0 0 0 1 0"/></filter>`;

function itemSvg(p, item, maxPx) {
  const shot = state.shots.get(item.shot);
  let [w, h] = item.width ? [item.width, item.height] : itemSize(item, shot);
  const rot = item.rotation;
  const [cw, ch] = rot % 180 ? [h, w] : [w, h]; // content size before rotation
  const k = maxPx ? Math.min(1, maxPx / Math.max(w, h)) : 1;
  const color = item.color ?? shot.color ?? 'color';
  let body;
  if (item.kind === 'photo') body = photo(item._art ?? 0, cw, ch, 'i');
  else if (item.kind === 'document') body = SCENES[shot.scene % SCENES.length].doc ? letter(cw, ch, item._n) : letter(cw, ch, item._n);
  else body = `<svg width="${cw}" height="${ch}" viewBox="0 0 ${W} ${H}" preserveAspectRatio="none">${sceneSvgBody(shot.scene)}</svg>`;
  const f = color === 'color' ? '' : ` filter="url(#${color})"`;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${Math.round(w * k)}" height="${Math.round(h * k)}" viewBox="0 0 ${w} ${h}">
<defs>${filters}</defs><g${f}><g transform="translate(${w / 2} ${h / 2}) rotate(${rot}) translate(${-cw / 2} ${-ch / 2})">${body}</g></g></svg>`;
}

// ---------------------------------------------------------------- scanning

// Seconds for the whole bed on the real LiDE 400 (preview ≈ 12 s, A4 300 dpi ≈ 15 s, 600 dpi ≈ 32 s),
// 3 s overhead, the rest by area. Same model as web/src/lib/geometry.ts; the mock runs 4× faster.
const BED = [[75, 12], [150, 12], [300, 15.4], [600, 33], [1200, 100], [2400, 340], [4800, 1300]];
function realSeconds(dpi, area) {
  let s = BED.at(-1)[1];
  if (dpi <= BED[0][0]) s = BED[0][1];
  else for (let i = 0; i < BED.length - 1; i++) {
    const [d0, s0] = BED[i], [d1, s1] = BED[i + 1];
    if (dpi <= d1) { s = s0 + ((s1 - s0) * (dpi - d0)) / (d1 - d0); break; }
  }
  return 3 + (s - 3) * (area[2] - area[0]) * (area[3] - area[1]);
}
const SPEEDUP = Number(process.env.MOCK_SPEEDUP ?? 4);
const WARMUP = 5;

function emitJob() {
  const j = state.job;
  if (j) broadcast('job', pub(j));
}

/** Run a scan job: `onDone(job)` after the scanning phase. Returns the job. */
function runJob(kind, project, dpi, area, seconds, onDone) {
  const job = {
    job: rid(), kind, project, state: 'scanning', progress: 0, dpi, area, live: null, shot: null, error: null,
    _scene: state.scene, _rows: 0, _cancel: false, _tick: 0,
  };
  state.job = job;
  broadcast('status', status());
  const t0 = Date.now();
  const iv = setInterval(() => {
    if (job._cancel) {
      clearInterval(iv);
      job.state = 'cancelled';
      emitJob();
      state.job = null;
      broadcast('status', status());
      return;
    }
    if (!state.connected) {
      clearInterval(iv);
      job.state = 'error';
      job.error = 'scanner disconnected';
      emitJob();
      state.job = null;
      return;
    }
    // like the LiDE 400: ≈ 5 s at 0 % (lamp, calibration, head to the start) before rows come in
    const el = (Date.now() - t0) / 1000 - WARMUP / SPEEDUP;
    if (el <= 0) return;
    job.progress = Math.min(1, Math.round((el / seconds) * 1000) / 1000);
    // the live image is refreshed about twice a second (job events come ~4/s), like platend
    if (!job.live || job.progress >= 1 || ++job._tick % 2 === 0) {
      job._rows = job.progress;
      job.live = `/api/live.jpg?v=${++state.liveRev}`;
    }
    if (job.progress >= 1) {
      clearInterval(iv);
      onDone(job);
    } else emitJob();
  }, 250);
  emitJob();
  return job;
}

function finishJob(job, ok = true) {
  job.state = ok ? 'done' : 'error';
  emitJob();
  setTimeout(() => {
    if (state.job === job) {
      state.job = null;
      broadcast('status', status());
    }
  }, 50);
}

function startPreview(dpi = 75) {
  return runJob('preview', null, dpi, [0, 0, 1, 1], Math.max(1, realSeconds(dpi, [0, 0, 1, 1]) - WARMUP) / SPEEDUP, (job) => {
    const scene = job._scene;
    const d = detect(scene);
    state.previewRev++;
    state.preview = {
      image: `/api/preview.jpg?v=${state.previewRev}`, width: W, height: H, dpi, orientation: state.settings.orientation,
      ...d, _scene: scene,
    };
    job.state = 'processing';
    emitJob();
    setTimeout(() => {
      broadcast('preview', pub(state.preview));
      finishJob(job);
    }, 350);
  });
}

function startScan(p, b) {
  const preset = b.preset ?? p.preset;
  const def = state.settings.presets[preset] ?? { dpi: 300, color: 'color' };
  const dpi = b.dpi ?? def.dpi;
  const color = b.color ?? def.color;
  const scene = state.scene;
  let area, regions = [];
  if (preset === 'photos') {
    regions = (b.regions ?? state.preview?.regions ?? []).filter((r) => r.kind === 'photo');
    if (!regions.length) throw Object.assign(new Error('no photo regions: run a preview first or pass regions'), { code: 400 });
    const [x0, y0, x1, y1] = bboxOf(regions.map((r) => r.corners));
    const mx = 3 / BED_MM[0], my = 3 / BED_MM[1];
    area = [Math.max(0, x0 - mx), Math.max(0, y0 - my), Math.min(1, x1 + mx), Math.min(1, y1 + my)];
  } else if (preset === 'document') {
    const doc = state.preview?.regions.find((r) => r.kind === 'document');
    area = b.area ?? (doc ? bboxOf([doc.corners]) : [0, 0, 1, 1]);
  } else {
    area = b.area ?? [0, 0, 1, 1];
  }
  area = area.map(round);
  const seconds = Math.max(1.5, (realSeconds(dpi, area) - WARMUP) / SPEEDUP);
  return runJob('scan', p.id, dpi, area, seconds, (job) => {
    const shot = { id: rid(), project: p.id, area, scene, dpi, color };
    state.shots.set(shot.id, shot);
    job.shot = shot.id;
    job.state = 'processing';
    emitJob();
    setTimeout(() => {
      const rel = (c) => c.map(([x, y]) => [round((x - area[0]) / (area[2] - area[0])), round((y - area[1]) / (area[3] - area[1]))]);
      const items = preset === 'photos'
        ? regions.map((r) => makeItem(p, shot, 'photo', rel(r.corners), { _art: artFor(scene, r.corners) }))
        : [makeItem(p, shot, preset === 'document' ? 'document' : 'raw', null)];
      for (const it of items) {
        p.items.push(it);
        broadcast('item', { project: p.id, item: pub(it), index: p.items.length - 1 });
      }
      items.forEach((it, k) => runProcessing(p, it, 600 + k * 450));
      touch(p);
      finishJob(job);
      state.scene++; // the user puts the next batch on the glass
    }, 500);
  });
}

// ---------------------------------------------------------------- buttons

function pressButton(n) {
  if (!state.connected) return 'no scanner';
  const action = state.settings.buttons[n] ?? 'none';
  broadcast('button', { button: n, action });
  if (state.job || action === 'none') return `button ${n}: ${action}${state.job ? ' (busy)' : ''}`;
  if (action === 'preview') startPreview();
  else {
    const p = state.projects.get(state.active);
    if (!p) { broadcast('error', { message: 'No active project for the scanner button' }); return 'no active project'; }
    try { startScan(p, { preset: action }); } catch (e) { broadcast('error', { message: e.message }); }
  }
  return `button ${n}: ${action}`;
}

if (process.env.MOCK_BUTTONS === '1') {
  let last = Date.now();
  setInterval(() => {
    const learning = Object.values(state.settings.buttons).every((a) => a === 'none');
    if (Date.now() - last >= (learning ? 20000 : 45000)) {
      last = Date.now();
      console.log(pressButton(1 + Math.floor(Math.random() * 5)));
    }
  }, 1000);
}

if (process.stdin.isTTY) {
  process.stdin.setRawMode(true);
  process.stdin.on('data', (d) => {
    const k = d.toString();
    if (k === '\u0003' || k === 'q') process.exit(0);
    if (k >= '1' && k <= '5') console.log(pressButton(Number(k)));
    if (k === 'u') {
      state.connected = !state.connected;
      broadcast('status', status());
      console.log(state.connected ? 'plugged in' : 'unplugged');
    }
  });
}

// ---------------------------------------------------------------- seed data

function seed() {
  const mk = (name, preset, daysAgo) => {
    const t = new Date(Date.now() - daysAgo * 864e5).toISOString();
    const p = { id: rid(), name, created: t, updated: t, preset, items: [] };
    state.projects.set(p.id, p);
    return p;
  };
  const addShot = (p, preset, scene, dpi, color = 'color') => {
    const d = detect(scene);
    let area, items;
    if (preset === 'photos') {
      const [x0, y0, x1, y1] = bboxOf(d.regions.map((r) => r.corners));
      area = [Math.max(0, x0 - 0.014), Math.max(0, y0 - 0.01), Math.min(1, x1 + 0.014), Math.min(1, y1 + 0.01)].map(round);
      const shot = { id: rid(), project: p.id, area, scene, dpi, color };
      state.shots.set(shot.id, shot);
      const rel = (c) => c.map(([x, y]) => [round((x - area[0]) / (area[2] - area[0])), round((y - area[1]) / (area[3] - area[1]))]);
      items = d.regions.map((r) => makeItem(p, shot, 'photo', rel(r.corners), { _art: artFor(scene, r.corners) }));
    } else {
      area = [0, 0, 1, 1];
      const shot = { id: rid(), project: p.id, area, scene, dpi, color };
      state.shots.set(shot.id, shot);
      items = [makeItem(p, shot, preset === 'document' ? 'document' : 'raw', null)];
    }
    for (const it of items) {
      const shot = state.shots.get(it.shot);
      const [w, h] = itemSize(it, shot);
      if (it.kind === 'document') it.detected_corners = detectPaper(shot);
      const [w2, h2] = it.detected_corners ? itemSize(it, shot) : [w, h];
      Object.assign(it, {
        state: 'ready', rev: 1, width: w2, height: h2, warnings: warningsFor(it, shot),
        image: `/files/${p.id}/items/${it.id}.${color === 'bw' ? 'png' : 'jpg'}?v=1`, thumb: `/files/${p.id}/thumbs/${it.id}.jpg?v=1`,
      });
      it._n = 1; // seeded items never fail
      p.items.push(it);
    }
  };
  const kids = mk('Quick scans', 'raw', 12);
  addShot(kids, 'raw', 0, 300);
  const tax = mk('Tax 2026', 'document', 5);
  for (let i = 0; i < 3; i++) addShot(tax, 'document', 1, 300, i === 2 ? 'bw' : 'color');
  const holiday = mk('Holiday 1998', 'photos', 0);
  addShot(holiday, 'photos', 0, 600);
  addShot(holiday, 'photos', 2, 600);
  state.active = holiday.id;
  state.scene = 0;
  // like a daemon that ran before: a stored preview, replayed to every new SSE client.
  // MOCK_NO_PREVIEW=1 starts without one (the UI then runs its auto-preview).
  if (process.env.MOCK_NO_PREVIEW !== '1') {
    state.previewRev++;
    state.preview = {
      image: `/api/preview.jpg?v=${state.previewRev}`, width: W, height: H, dpi: 75,
      orientation: state.settings.orientation, ...detect(0), _scene: 0,
    };
  }
}
seed();

// ---------------------------------------------------------------- HTTP

function send(res, code, body, headers = {}) {
  if (body === undefined) { res.writeHead(code, headers); return res.end(); }
  const data = typeof body === 'string' || Buffer.isBuffer(body) ? body : JSON.stringify(body);
  res.writeHead(code, { 'Content-Type': typeof body === 'object' && !Buffer.isBuffer(body) ? 'application/json' : 'text/plain; charset=utf-8', ...headers });
  res.end(data);
}
const err = (res, code, msg) => send(res, code, { error: msg });
const svg = (res, s, extra = {}) => send(res, 200, s, { 'Content-Type': 'image/svg+xml', 'Cache-Control': 'no-cache', ...extra });

async function readJson(req) {
  let s = '';
  for await (const c of req) s += c;
  if (!s) return {};
  return JSON.parse(s);
}

const mime = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml', '.png': 'image/png', '.json': 'application/json', '.txt': 'text/plain; charset=utf-8', '.ico': 'image/x-icon' };

function serveStatic(req, res, url) {
  if (!fs.existsSync(DIST)) {
    return send(res, 200, 'platen mock API is running. Start the UI with `npm run dev` (http://localhost:5173), or `npm run build` to serve it from here.');
  }
  let f = path.join(DIST, path.normalize(decodeURIComponent(url.pathname)).replace(/^(\.\.[/\\])+/, ''));
  if (!f.startsWith(DIST) || !fs.existsSync(f) || fs.statSync(f).isDirectory()) f = path.join(DIST, 'index.html');
  res.writeHead(200, { 'Content-Type': mime[path.extname(f)] ?? 'application/octet-stream' });
  fs.createReadStream(f).pipe(res);
}

const routes = [];
const route = (method, pattern, fn) => routes.push({ method, re: new RegExp(`^${pattern.replace(/:(\w+)/g, '(?<$1>[^/]+)')}$`), fn });

route('GET', '/api/status', (q, r) => send(r, 200, status()));

route('GET', '/api/events', (req, res) => {
  res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache', Connection: 'keep-alive' });
  res.write(`retry: 2000\nevent: status\ndata: ${JSON.stringify(status())}\n\n`);
  // like platend: the latest preview right after the first status, so a reloaded page gets its regions
  if (state.preview) res.write(`event: preview\ndata: ${JSON.stringify(pub(state.preview))}\n\n`);
  clients.add(res);
  req.on('close', () => clients.delete(res));
});

route('PUT', '/api/settings', async (req, res) => {
  const b = await readJson(req);
  // like platend: unknown keys are a 400, nested objects (presets, buttons) are merged
  const unknown = Object.keys(b).find((k) => !['orientation', 'auto_preview', 'presets', 'buttons'].includes(k));
  if (unknown) return err(res, 400, `unknown setting ${unknown}`);
  if (b.auto_preview !== undefined && typeof b.auto_preview !== 'boolean') return err(res, 400, 'auto_preview must be a boolean');
  const s = structuredClone(state.settings);
  if (b.orientation !== undefined) {
    if (b.orientation !== 0 && b.orientation !== 180) return err(res, 400, 'orientation must be 0 or 180');
    s.orientation = b.orientation;
  }
  if (typeof b.auto_preview === 'boolean') s.auto_preview = b.auto_preview;
  if (b.presets) {
    for (const [k, v] of Object.entries(b.presets)) {
      if (!s.presets[k]) return err(res, 400, `unknown preset ${k}`);
      if (v.dpi !== undefined && !(Number.isInteger(v.dpi) && v.dpi >= 25 && v.dpi <= 9600)) return err(res, 400, 'dpi must be a number from 25 to 9600');
      if (v.color !== undefined && !['color', 'gray', 'bw', 'original'].includes(v.color)) return err(res, 400, 'color must be color, gray, bw or original');
      s.presets[k] = { ...s.presets[k], ...(v.dpi !== undefined && { dpi: v.dpi }), ...(v.color !== undefined && { color: v.color }) };
    }
  }
  if (b.buttons) {
    for (const [k, v] of Object.entries(b.buttons)) {
      if (!/^\d+$/.test(k) || +k < 1 || +k > 32) return err(res, 400, 'button names are numbers from 1 to 32');
      if (!['photos', 'document', 'raw', 'preview', 'none'].includes(v)) return err(res, 400, 'button action must be document, photos, raw, preview or none');
      s.buttons[k] = v;
    }
  }
  state.settings = s;
  broadcast('status', status());
  send(res, 200, status());
});

route('PUT', '/api/active', async (req, res) => {
  const b = await readJson(req);
  if (b.project !== null && !state.projects.has(b.project)) return err(res, 404, 'project not found');
  state.active = b.project;
  broadcast('status', status());
  send(res, 200, status());
});

route('POST', '/api/preview', async (req, res) => {
  if (!state.connected) return err(res, 503, 'no scanner');
  if (state.job) return err(res, 409, 'scanner busy');
  const b = await readJson(req);
  send(res, 202, pub(startPreview(b.dpi ?? 75)));
});

route('GET', '/api/preview.jpg', (q, r) => (state.preview ? svg(r, previewSvg(state.preview._scene)) : err(r, 404, 'no preview yet')));

route('GET', '/api/live.jpg', (q, r) => {
  const j = state.job;
  if (!j || j._rows <= 0) return err(r, 404, 'idle');
  svg(r, areaSvg(j._scene, j.area, j._rows));
});

route('POST', '/api/scan/cancel', (q, r) => {
  if (state.job && state.job.state === 'scanning') state.job._cancel = true;
  send(r, 204);
});

route('GET', '/api/projects', (q, r) =>
  send(r, 200, [...state.projects.values()].sort((a, b) => b.created.localeCompare(a.created)).map(summary)));

route('POST', '/api/projects', async (req, res) => {
  const b = await readJson(req);
  const name = typeof b.name === 'string' && b.name.trim() ? b.name.trim() : 'Untitled';
  const preset = ['photos', 'document', 'raw'].includes(b.preset) ? b.preset : 'photos';
  const p = { id: rid(), name, created: now(), updated: now(), preset, items: [] };
  state.projects.set(p.id, p);
  broadcast('project', summary(p));
  send(res, 201, full(p));
});

const getP = (res, id) => state.projects.get(id) ?? (err(res, 404, 'project not found'), null);

route('GET', '/api/projects/:id', (req, res, m) => {
  const p = getP(res, m.id);
  if (p) send(res, 200, full(p));
});

route('PATCH', '/api/projects/:id', async (req, res, m) => {
  const p = getP(res, m.id);
  if (!p) return;
  const b = await readJson(req);
  if (b.order) {
    const ids = new Set(p.items.map((x) => x.id));
    if (b.order.length !== ids.size || !b.order.every((id) => ids.delete(id))) return err(res, 400, 'order must contain every item id exactly once');
    const byId = new Map(p.items.map((x) => [x.id, x]));
    p.items = b.order.map((id) => byId.get(id));
  }
  if (b.name) p.name = b.name;
  if (b.preset) {
    if (!['photos', 'document', 'raw'].includes(b.preset)) return err(res, 400, 'bad preset');
    p.preset = b.preset;
  }
  touch(p);
  send(res, 200, full(p));
});

route('DELETE', '/api/projects/:id', (req, res, m) => {
  if (!getP(res, m.id)) return;
  state.projects.delete(m.id);
  broadcast('project_deleted', { id: m.id });
  if (state.active === m.id) { state.active = null; broadcast('status', status()); }
  send(res, 204);
});

route('POST', '/api/projects/:id/scan', async (req, res, m) => {
  const p = getP(res, m.id);
  if (!p) return;
  if (!state.connected) return err(res, 503, 'no scanner');
  if (state.job) return err(res, 409, 'scanner busy');
  const b = await readJson(req);
  if (b.preset && !['photos', 'document', 'raw'].includes(b.preset)) return err(res, 400, 'bad preset');
  try {
    send(res, 202, pub(startScan(p, b)));
  } catch (e) {
    err(res, e.code ?? 500, e.message);
  }
});

const getItem = (res, p, id) => p.items.find((x) => x.id === id) ?? (err(res, 404, 'item not found'), null);

route('PATCH', '/api/projects/:id/items/:item', async (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const item = getItem(res, p, m.item); if (!item) return;
  const b = await readJson(req);
  if (b.rotation !== undefined) {
    if (![0, 90, 180, 270].includes(b.rotation)) return err(res, 400, 'rotation must be 0/90/180/270');
    item.rotation = b.rotation;
  }
  if (b.corners !== undefined) item.corners = b.corners;
  if (b.color !== undefined) item.color = b.color;
  runProcessing(p, item, 500 + Math.random() * 500);
  send(res, 200, pub(item));
});

route('POST', '/api/projects/:id/items/:item/reprocess', (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const item = getItem(res, p, m.item); if (!item) return;
  runProcessing(p, item);
  send(res, 200, pub(item));
});

route('DELETE', '/api/projects/:id/items/:item', (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const item = getItem(res, p, m.item); if (!item) return;
  p.items.splice(p.items.indexOf(item), 1);
  if (!p.items.some((x) => x.shot === item.shot)) state.shots.delete(item.shot);
  broadcast('item_deleted', { project: p.id, item: item.id });
  touch(p);
  send(res, 204);
});

route('POST', '/api/projects/:id/export', async (req, res, m) => {
  const p = getP(res, m.id); if (!p) return;
  const b = await readJson(req);
  if (b.format !== 'pdf' && b.format !== 'zip') return err(res, 400, 'format must be pdf or zip');
  const items = b.items ? p.items.filter((x) => b.items.includes(x.id)) : p.items;
  if (!items.length) return err(res, 400, 'nothing to export');
  const job = { job: rid(), project: p.id, state: 'running', progress: 0, download: null, error: null, _req: b, _name: p.name };
  state.exports.set(job.job, job);
  const iv = setInterval(() => {
    job.progress = Math.min(1, Math.round((job.progress + 0.1) * 100) / 100);
    if (job.progress >= 1) {
      clearInterval(iv);
      job.state = 'done';
      job.download = `/api/exports/${job.job}/download`;
    }
    broadcast('export', pub(job));
  }, 300);
  broadcast('export', pub(job));
  send(res, 202, { job: job.job });
});

route('GET', '/api/exports/:job', (req, res, m) => {
  const j = state.exports.get(m.job);
  j ? send(res, 200, pub(j)) : err(res, 404, 'job not found');
});

route('GET', '/api/exports/:job/download', (req, res, m) => {
  const j = state.exports.get(m.job);
  if (!j || j.state !== 'done') return err(res, 404, 'not ready');
  const safe = j._name.replace(/[^\w.-]+/g, '_');
  if (j._req.format === 'pdf') {
    const pdf = '%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj 3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n';
    return send(res, 200, pdf, { 'Content-Type': 'application/pdf', 'Content-Disposition': `attachment; filename="${safe}.pdf"` });
  }
  const zip = Buffer.from([0x50, 0x4b, 0x05, 0x06, ...new Array(18).fill(0)]);
  send(res, 200, zip, { 'Content-Type': 'application/zip', 'Content-Disposition': `attachment; filename="${safe}.zip"` });
});

// files: /files/<project>/<raw|items|thumbs>/<file>
route('GET', '/files/:project/:kind/:file', (req, res, m) => {
  const p = state.projects.get(m.project);
  if (!p) return err(res, 404, 'not found');
  const stem = m.file.replace(/\.[^.]+$/, '');
  const dl = new URL(req.url, 'http://x').searchParams.get('download') === '1';
  if (m.kind === 'raw') {
    const shot = state.shots.get(stem);
    if (!shot) return err(res, 404, 'not found');
    const area = shot.area;
    return svg(res, areaSvg(shot.scene, area, 1, 1600), dl ? { 'Content-Disposition': `attachment; filename="${p.name}-scan-${stem}.svg"` } : {});
  }
  const item = p.items.find((x) => x.id === stem);
  if (!item || item.state !== 'ready') return err(res, 404, 'not found');
  const n = p.items.indexOf(item) + 1;
  const s = itemSvg(p, item, m.kind === 'thumbs' ? 400 : 0);
  svg(res, s, { 'Cache-Control': 'max-age=3600', ...(dl ? { 'Content-Disposition': `attachment; filename="${p.name}-${String(n).padStart(3, '0')}.svg"` } : {}) });
});

// mock controls
route('POST', '/mock/unplug', (q, r) => { state.connected = false; broadcast('status', status()); send(r, 200, 'unplugged\n'); });
route('POST', '/mock/plug', (q, r) => { state.connected = true; broadcast('status', status()); send(r, 200, 'plugged\n'); });
route('POST', '/mock/button/:n', (q, r, m) => send(r, 200, pressButton(Number(m.n)) + '\n'));

http.createServer(async (req, res) => {
  const url = new URL(req.url ?? '/', 'http://x');
  try {
    for (const r of routes) {
      if (r.method !== req.method) continue;
      const m = r.re.exec(url.pathname);
      if (m) return await r.fn(req, res, m.groups ?? {});
    }
    if (url.pathname.startsWith('/api/') || url.pathname.startsWith('/files/')) return err(res, 404, 'not found');
    if (req.method === 'GET') return serveStatic(req, res, url);
    err(res, 405, 'method not allowed');
  } catch (e) {
    console.error(e);
    if (!res.headersSent) err(res, 400, String(e?.message ?? e));
  }
}).listen(PORT, () => {
  console.log(`platen mock on http://localhost:${PORT}  (UI dev server: npm run dev -> http://localhost:5173)`);
  console.log('  keys: 1–5 = scanner button, u = unplug/plug, q = quit');
  console.log('  curl -X POST localhost:%d/mock/button/1 | /mock/unplug | /mock/plug', PORT);
  if (process.env.MOCK_BUTTONS === '1') console.log('  MOCK_BUTTONS=1: random button press every ~45 s (~20 s in learn mode)');
});
