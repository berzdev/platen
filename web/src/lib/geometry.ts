// Coordinates (docs/api.md "Coordinates"): the API speaks scanner coordinates, fractions 0..1 of
// the scan image as the scanner delivers it. The UI shows it rotated by settings.orientation
// (0 or 180). A 180° turn maps (x, y) -> (1 - x, 1 - y) and is its own inverse, and it keeps the
// clockwise corner order, so converting both ways is the same function.
import type { Area, Corners, Point } from './types';

export function orient(p: Point, flip: boolean): Point {
  return flip ? [1 - p[0], 1 - p[1]] : [p[0], p[1]];
}

export function orientCorners(c: Corners, flip: boolean): Corners {
  return c.map((p) => orient(p, flip)) as Corners;
}

export const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

export function centroid(c: Corners): Point {
  return [(c[0][0] + c[1][0] + c[2][0] + c[3][0]) / 4, (c[0][1] + c[1][1] + c[2][1] + c[3][1]) / 4];
}

export function bbox(c: Corners[]): Area {
  const xs = c.flatMap((q) => q.map((p) => p[0]));
  const ys = c.flatMap((q) => q.map((p) => p[1]));
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
}

/** Axis-aligned rectangle as corners, clockwise from top-left. */
export function rectCorners(x0: number, y0: number, x1: number, y1: number): Corners {
  const [a, b] = [Math.min(x0, x1), Math.max(x0, x1)];
  const [c, d] = [Math.min(y0, y1), Math.max(y0, y1)];
  return [[a, c], [b, c], [b, d], [a, d]];
}

/**
 * Rotate corners around their centroid by `deg`. Works in a pixel space (`aspect` = width/height
 * of the bed) so a rotated rectangle stays a rectangle on screen.
 */
export function rotateCorners(c: Corners, deg: number, aspect: number): Corners {
  const [cx, cy] = centroid(c);
  const r = (deg * Math.PI) / 180;
  const cos = Math.cos(r), sin = Math.sin(r);
  return c.map(([x, y]) => {
    const dx = (x - cx) * aspect, dy = y - cy;
    return [cx + (dx * cos - dy * sin) / aspect, cy + dx * sin + dy * cos];
  }) as Corners;
}

/** Move corners by (dx, dy), clamped so the whole quad stays on the bed. */
export function moveCorners(c: Corners, dx: number, dy: number): Corners {
  const [x0, y0, x1, y1] = bbox([c]);
  const mx = Math.min(Math.max(dx, -x0), 1 - x1);
  const my = Math.min(Math.max(dy, -y0), 1 - y1);
  return c.map(([x, y]) => [x + mx, y + my]) as Corners;
}

/**
 * Start the clockwise corner list at the corner nearest the top-left *as the user sees it*.
 * The daemon already orders photo corners that way; the worker's `detected_corners` of a
 * document come in scanner order, which under orientation 180 starts at the user's bottom-right.
 */
export function userCorners(c: Corners, flip: boolean): Corners {
  let k = 0, best = Infinity;
  c.forEach((p, i) => {
    const [x, y] = orient(p, flip);
    if (x + y < best - 1e-9) { best = x + y; k = i; }
  });
  return [0, 1, 2, 3].map((i) => [...c[(i + k) % 4]] as Point) as Corners;
}

/** Sort regions in reading order as the user sees them (top to bottom, then left to right). */
export function readingOrder<T extends { corners: Corners }>(rs: T[], flip: boolean): T[] {
  const key = (r: T) => orient(centroid(r.corners), flip);
  return [...rs].sort((a, b) => {
    const [ax, ay] = key(a), [bx, by] = key(b);
    return Math.abs(ay - by) > 0.08 ? ay - by : ax - bx;
  });
}

/** Edge length of a quad in mm (for labels like "10 × 15 cm"). */
export function sizeMm(c: Corners, bedMm: [number, number]): [number, number] {
  const d = (a: Point, b: Point) => Math.hypot((a[0] - b[0]) * bedMm[0], (a[1] - b[1]) * bedMm[1]);
  return [(d(c[0], c[1]) + d(c[3], c[2])) / 2, (d(c[1], c[2]) + d(c[0], c[3])) / 2];
}

// ---- scan time / size estimate -------------------------------------------------------------
// Measured on the LiDE 400 (docs/api.md): the 75 dpi preview of the whole bed ≈ 12 s (it scans at
// 150 dpi), A4 at 300 dpi ≈ 15 s, at 600 dpi ≈ 32 s. Higher values are extrapolated. A fixed
// start-up overhead, the rest scales with the scanned area.
const BED_SECONDS: [number, number][] = [[75, 12], [150, 12], [300, 15.4], [600, 33], [1200, 100], [2400, 340], [4800, 1300]];
const OVERHEAD = 3;

function bedSeconds(dpi: number): number {
  if (dpi <= BED_SECONDS[0][0]) return BED_SECONDS[0][1];
  for (let i = 0; i < BED_SECONDS.length - 1; i++) {
    const [d0, s0] = BED_SECONDS[i], [d1, s1] = BED_SECONDS[i + 1];
    if (dpi <= d1) return s0 + ((s1 - s0) * (dpi - d0)) / (d1 - d0);
  }
  return BED_SECONDS[BED_SECONDS.length - 1][1];
}

export interface Estimate { seconds: number; megapixels: number; mb: number }

/** Rough time / pixel count / JPEG size for scanning `area` (fractions of the bed). */
export function estimate(area: Area, dpi: number, bedMm: [number, number], color = true): Estimate {
  const fw = Math.max(0, area[2] - area[0]), fh = Math.max(0, area[3] - area[1]);
  const wIn = (fw * bedMm[0]) / 25.4;
  const hIn = (fh * bedMm[1]) / 25.4;
  const px = wIn * dpi * hIn * dpi;
  return {
    seconds: OVERHEAD + (bedSeconds(dpi) - OVERHEAD) * fw * fh,
    megapixels: px / 1e6,
    mb: (px * (color ? 3 : 1)) / 12 / 1e6, // JPEG q≈90 ≈ 1:12
  };
}

export function fmtDuration(s: number): string {
  s = Math.round(s);
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  const r = s % 60;
  return r ? `${m} min ${r} s` : `${m} min`;
}
