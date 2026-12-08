"""The `detect` command: find photos / a document on a preview of the whole bed.

Pipeline (at <= 75-100 dpi, see docs/processing.md):
1. lid model (lid.py), distance of every pixel from the lid,
2. foreground = hysteresis threshold on that distance + long edges (white paper on the white
   lid only shows its edge), closed, holes filled, opened, small specks removed,
3. per connected component: rectangle fit on the outline; components that are not
   rectangular (photos touching each other) are split at their necks (distance transform +
   watershed), recursively,
4. every rectangle is classified photo/document, gets a confidence, corners in fractions.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

import cv2
import numpy as np

from . import lid as lidmod
from .log import log

ANALYSIS_DPI = 75.0
SMALL_MM = 20.0  # items with a side below this are flagged/low confidence


@dataclass
class Rect:
    cx: float
    cy: float
    w: float  # along e1
    h: float  # along e2
    phi: float  # radians, direction of e1 in image coordinates (y down)

    def corners(self) -> np.ndarray:
        e1 = np.array([math.cos(self.phi), math.sin(self.phi)])
        e2 = np.array([-math.sin(self.phi), math.cos(self.phi)])
        c = np.array([self.cx, self.cy])
        hw, hh = self.w / 2, self.h / 2
        return np.array([c - hw * e1 - hh * e2, c + hw * e1 - hh * e2, c + hw * e1 + hh * e2, c - hw * e1 + hh * e2])

    @property
    def area(self) -> float:
        return self.w * self.h


def _norm_phi(phi: float, w: float, h: float) -> tuple[float, float, float]:
    """Bring phi into (-45, 45] degrees, swapping w/h as needed."""
    while phi > math.pi / 4:
        phi -= math.pi / 2
        w, h = h, w
    while phi <= -math.pi / 4:
        phi += math.pi / 2
        w, h = h, w
    return phi, w, h


def rect_from_min_area(points: np.ndarray) -> Rect:
    (cx, cy), (w, h), ang = cv2.minAreaRect(points.astype(np.float32).reshape(-1, 1, 2))
    phi, w, h = _norm_phi(math.radians(ang), w, h)
    return Rect(cx, cy, w, h, phi)


def fit_rect(points: np.ndarray, init: Rect, iters: int = 3, end_skip: float = 0.12) -> Rect:
    """Fit a rectangle to outline points: each side robustly (Huber line fit, median position),
    ignoring the ends of the sides (rounded corners, neighbours touching)."""
    pts = points.reshape(-1, 2).astype(np.float64)
    r = init
    for it in range(iters):
        e1 = np.array([math.cos(r.phi), math.sin(r.phi)])
        e2 = np.array([-math.sin(r.phi), math.cos(r.phi)])
        u = pts @ e1
        v = pts @ e2
        cu, cv_ = np.array([r.cx, r.cy]) @ e1, np.array([r.cx, r.cy]) @ e2
        u0, u1, v0, v1 = cu - r.w / 2, cu + r.w / 2, cv_ - r.h / 2, cv_ + r.h / 2
        d = np.stack([np.abs(u - u0), np.abs(u - u1), np.abs(v - v0), np.abs(v - v1)], 1)
        side = np.argmin(d, 1)
        tol = max(2.0, 0.04 * min(r.w, r.h))
        near = d[np.arange(len(pts)), side] < tol * (3 if it == 0 else 1.5)
        su = (u - u0) / max(r.w, 1e-6)
        sv = (v - v0) / max(r.h, 1e-6)
        inner_v = (sv > end_skip) & (sv < 1 - end_skip)
        inner_u = (su > end_skip) & (su < 1 - end_skip)
        sel = [near & (side == 0) & inner_v, near & (side == 1) & inner_v, near & (side == 2) & inner_u, near & (side == 3) & inner_u]
        # angle: per side, deviation of the fitted line from its expected direction
        devs, wts = [], []
        for k, s in enumerate(sel):
            if s.sum() < 6:
                continue
            sp = pts[s]
            if len(sp) > 300:  # plenty for a line; keeps the fit fast
                sp = sp[:: int(math.ceil(len(sp) / 300))]
            vx, vy, _, _ = cv2.fitLine(sp.astype(np.float32), cv2.DIST_HUBER, 0, 0.01, 0.01).ravel()
            a = math.atan2(vy, vx)
            ref = r.phi if k >= 2 else r.phi + math.pi / 2
            dev = (a - ref + math.pi / 2) % math.pi - math.pi / 2
            if abs(dev) < math.radians(8):
                devs.append(dev)
                wts.append(float(s.sum()))
        if devs:
            order = np.argsort(devs)
            cw = np.cumsum(np.asarray(wts)[order])
            dev = float(np.asarray(devs)[order][np.searchsorted(cw, cw[-1] / 2)])
            phi = r.phi + dev
        else:
            phi = r.phi
        e1 = np.array([math.cos(phi), math.sin(phi)])
        e2 = np.array([-math.sin(phi), math.cos(phi)])
        u = pts @ e1
        v = pts @ e2
        pos = []
        for k, s in enumerate(sel):
            vals = (u if k < 2 else v)[s]
            if vals.size >= 4:
                pos.append(float(np.median(vals)))
            else:
                pos.append([u0, u1, v0, v1][k])
        nu0, nu1, nv0, nv1 = pos
        if nu1 - nu0 < 2 or nv1 - nv0 < 2:
            break
        c = e1 * (nu0 + nu1) / 2 + e2 * (nv0 + nv1) / 2
        r = Rect(float(c[0]), float(c[1]), nu1 - nu0, nv1 - nv0, phi)
    phi, w, h = _norm_phi(r.phi, r.w, r.h)
    return Rect(r.cx, r.cy, w, h, phi)


def _outline(mask: np.ndarray) -> np.ndarray:
    cnts, _ = cv2.findContours(mask.astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    if not cnts:
        return np.zeros((0, 2), np.float32)
    c = max(cnts, key=cv2.contourArea)
    return c.reshape(-1, 2).astype(np.float32)


def _fill_ratio(mask: np.ndarray, r: Rect) -> float:
    return float(mask.sum()) / max(1.0, r.area)


def _split(mask: np.ndarray, min_area: float) -> list[np.ndarray] | None:
    """Split a blob at its necks: seeds = distinct cores of the distance transform."""
    dist = cv2.distanceTransform(mask.astype(np.uint8), cv2.DIST_L2, 5)
    dmax = float(dist.max())
    if dmax < 3:
        return None
    # erode step by step (thin bridges first): the first radius at which the blob falls apart
    # into >= 2 sizeable cores gives the seeds
    radii = [t for t in (1.5, 2.5, 3.5, 5, 7, 10, 14, 20, 28, 40, 56) if t < 0.8 * dmax]
    for t in radii:
        core = (dist > t).astype(np.uint8)
        n, lab, stats, _ = cv2.connectedComponentsWithStats(core, connectivity=8)
        big = [i for i in range(1, n) if stats[i, cv2.CC_STAT_AREA] >= max(8, 0.01 * min_area)]
        if len(big) >= 2:
            # opening by reconstruction: each core grown back by the erosion radius gives the
            # item without the bridge (exact for rectangles, which a watershed is not)
            k = cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * int(math.ceil(t)) + 3,) * 2)
            parts = []
            taken = np.zeros(mask.shape, bool)
            for i in sorted(big, key=lambda i: -stats[i, cv2.CC_STAT_AREA]):
                p = (cv2.dilate((lab == i).astype(np.uint8), k) > 0) & (mask > 0) & ~taken
                taken |= p
                parts.append(p.astype(np.uint8))
            parts = [p for p in parts if p.sum() >= min_area]
            if len(parts) >= 2:
                return parts
    return None


def _piece_fit(mask: np.ndarray) -> tuple[Rect, float] | None:
    pts = _outline(mask)
    if len(pts) < 8:
        return None
    r = fit_rect(pts, rect_from_min_area(pts))
    filled = np.zeros(mask.shape, np.uint8)
    cv2.fillPoly(filled, [pts.astype(np.int32)], 1)
    return r, min(1.0, _fill_ratio(filled, r))


def _line_cuts(mask: np.ndarray, edges: np.ndarray, ppm: float, max_lines: int = 30) -> list[tuple[tuple[int, int, int, int], float]]:
    """Long straight edges inside a blob: candidate borders between items that touch.

    Returns [(segment, covered length)]: collinear Hough segments (same direction within 2 deg,
    within 2 px) are grouped, the covered length is their summed length.
    """
    inner = cv2.erode(mask, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (5, 5)))
    e = (edges & (inner > 0)).astype(np.uint8) * 255
    if not e.any():
        return []
    min_len = 8 * ppm
    lines = cv2.HoughLinesP(e, 1, np.pi / 360, threshold=int(min_len * 0.6), minLineLength=min_len, maxLineGap=2 * ppm)
    if lines is None:
        return []
    segs = sorted((tuple(int(v) for v in l) for l in np.asarray(lines).reshape(-1, 4)), key=lambda l: -math.hypot(l[2] - l[0], l[3] - l[1]))
    groups: list[list] = []  # [representative segment, covered length, angle, normal, offset]
    for l in segs:
        a = math.atan2(l[3] - l[1], l[2] - l[0])
        ln = math.hypot(l[2] - l[0], l[3] - l[1])
        mid = np.array([(l[0] + l[2]) / 2, (l[1] + l[3]) / 2])
        for g in groups:
            if abs((a - g[2] + math.pi / 2) % math.pi - math.pi / 2) < math.radians(2) and abs(mid @ g[3] - g[4]) < 2.5:
                g[1] += ln
                break
        else:
            n = np.array([-math.sin(a), math.cos(a)])
            groups.append([l, ln, a, n, float(mid @ n)])
    groups.sort(key=lambda g: -g[1])
    return [(g[0], g[1]) for g in groups[:max_lines] if g[1] >= 20 * ppm]


def _cut(mask: np.ndarray, line: tuple[int, int, int, int], min_area: float, covered: float | None = None,
         min_cover: float = 0.85) -> list[np.ndarray] | None:
    """Cut the blob along the (extended) line, only where the line runs inside the blob and is
    connected to the detected segment."""
    h, w = mask.shape
    x0, y0, x1, y1 = line
    d = np.array([x1 - x0, y1 - y0], np.float64)
    d /= max(1e-9, np.linalg.norm(d))
    big = 2 * (h + w)
    p0 = np.array([x0, y0]) - d * big
    p1 = np.array([x1, y1]) + d * big
    cut = np.zeros((h, w), np.uint8)
    cv2.line(cut, tuple(np.round(p0).astype(int)), tuple(np.round(p1).astype(int)), 1, 2)
    cut &= mask
    n, lab = cv2.connectedComponents(cut, connectivity=8)
    seg = np.zeros((h, w), np.uint8)
    cv2.line(seg, (x0, y0), (x1, y1), 1, 2)
    ids = np.unique(lab[(seg > 0) & (cut > 0)])
    ids = ids[ids > 0]
    if ids.size == 0:
        return None
    sel = np.isin(lab, ids)
    ys, xs = np.nonzero(sel)
    proj = xs * d[0] + ys * d[1]
    cut_len = float(proj.max() - proj.min() + 1)
    seg_len = (covered if covered is not None else math.hypot(x1 - x0, y1 - y0)) + 1
    if seg_len < min_cover * cut_len:
        return None  # a border between touching items is an edge along the whole contact
    rest = (mask > 0) & ~sel
    n, lab = cv2.connectedComponents(rest.astype(np.uint8), connectivity=4)
    parts = [(lab == i) for i in range(1, n)]
    parts = [p for p in parts if p.sum() >= min_area]
    if len(parts) < 2:
        return None
    return [p.astype(np.uint8) for p in parts]


def _score(parts: list[np.ndarray], min_side: float = 0.0) -> tuple[float, float]:
    """Area-weighted mean and minimum rectangularity of the parts."""
    fits = [_piece_fit(p) for p in parts]
    if any(f is None for f in fits):
        return 0.0, 0.0
    if min_side and min(min(f[0].w, f[0].h) for f in fits) < min_side:
        return 0.0, 0.0
    areas = np.array([float(p.sum()) for p in parts])
    fills = np.array([f[1] for f in fits])
    return float((fills * areas).sum() / areas.sum()), float(fills.min())


def _valley(L: np.ndarray, line: tuple[int, int, int, int]) -> float:
    """How much darker the line is than both sides 3 px away (0 for a step edge)."""
    x0, y0, x1, y1 = line
    d = np.array([x1 - x0, y1 - y0], np.float64)
    ln = np.linalg.norm(d)
    if ln < 1:
        return 0.0
    d /= ln
    n = np.array([-d[1], d[0]])
    t = np.linspace(0, ln, max(2, int(ln)))
    pts = np.array([x0, y0]) + t[:, None] * d
    prof = []
    for o in (-3, -1, 0, 1, 3):
        p = pts + o * n
        mx, my = p[:, 0].astype(np.float32).reshape(1, -1), p[:, 1].astype(np.float32).reshape(1, -1)
        prof.append(cv2.remap(L, mx, my, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE).ravel())
    a, m1, c, p1, b = prof
    centre = np.minimum(np.minimum(m1, c), p1)
    depth = np.minimum(a, b) - centre
    return float(np.median(np.clip(depth, 0, None)))


def _fit_component(mask: np.ndarray, ctx: dict, depth: int = 0) -> list[tuple[Rect, float, bool]]:
    """Rectangles for one blob: [(rect, fill_ratio, was_split)].

    A blob that is not one good rectangle is split: at a neck (items touching at a corner or
    a short stretch) or along a long straight edge inside it (items touching along a side).
    """
    pts = _outline(mask)
    if len(pts) < 8:
        return []
    filled = np.zeros(mask.shape, np.uint8)  # the outline counts, not holes
    cv2.fillPoly(filled, [pts.astype(np.int32)], 1)
    mask = filled
    # outline points on the scan border are the border, not the item's edge (items sticking out)
    ox, oy, (W, H) = ctx["ox"], ctx["oy"], ctx["shape"]
    gx, gy = pts[:, 0] + ox, pts[:, 1] + oy
    real = (gx > 0.5) & (gy > 0.5) & (gx < W - 1.5) & (gy < H - 1.5)
    r = fit_rect(pts[real] if real.sum() >= 8 else pts, rect_from_min_area(pts))
    f = min(1.0, _fill_ratio(mask, r))
    ppm, min_area = ctx["ppm"], ctx["min_area"]
    one = [(r, f, depth > 0)]
    if depth >= 4:
        return one
    big = min(r.w, r.h) > 130 * ppm or max(r.w, r.h) > 200 * ppm
    if f >= 0.95 and not big:
        return one
    candidates = []
    parts = _split(mask, min_area)
    if parts:
        candidates.append((parts, 0.0))
    is_doc = big and ctx["classify"](r) == "document"
    if not is_doc:
        for line, covered in _line_cuts(mask, ctx["edges"], ppm):
            parts = _cut(mask, line, min_area, covered)
            if parts:
                # tie-break between equally good cuts: the border between two prints is a thin
                # dark line (paper edges, shadow); an edge in the content or between a white
                # border and the picture is a step
                candidates.append((parts, 15 * ppm, _valley(ctx["L"], line)))
    best, best_key = None, (-1.0, 0.0)
    for parts, min_side, *rest in candidates:
        s = _score(parts, min_side=min_side)
        # a split must explain the blob clearly better; when the blob is already a good
        # rectangle (a big one), every part must be one too
        need_mean = f + 0.03 if f < 0.95 else 0.95
        need_min = 0.8 if f < 0.95 else 0.95
        key = (round(s[0], 2), rest[0] if rest else 0.0)
        if s[0] >= need_mean and s[1] >= need_min and key > best_key:
            best, best_key = parts, key
    if best is None:
        return one
    out = []
    for p in best:
        out += _fit_component(p, ctx, depth + 1)
    return out or one


def foreground(lab: np.ndarray, lid: lidmod.Lid, px_per_mm: float, bg_edges: np.ndarray | None = None) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Binary item mask (uint8 0/1), the distance map and the edge map."""
    dist = lidmod.distance(lab, lid)
    t_hi = max(7.0, 8.0 * lid.sigma)
    t_lo = max(4.0, 4.5 * lid.sigma)
    strong = dist > t_hi
    weak = (dist > t_lo).astype(np.uint8)
    n, lab_w = cv2.connectedComponents(weak, connectivity=8)
    keep = np.zeros(n, bool)
    keep[np.unique(lab_w[strong])] = True
    keep[0] = False
    fg = keep[lab_w]
    # edges: white paper on the white lid often differs only by its edge (shadow line)
    L8 = np.clip(lab[..., 0], 0, 255).astype(np.uint8)
    lo = max(8.0, 10 * lid.sigma)
    edges = cv2.Canny(L8, lo, 2.5 * lo, L2gradient=True) > 0
    all_edges = edges.copy()
    if bg_edges is not None:  # edges already in the empty-bed preview are not items
        edges &= ~(cv2.dilate(bg_edges.astype(np.uint8), np.ones((5, 5), np.uint8)) > 0)
    if edges.any():
        n, le, st, _ = cv2.connectedComponentsWithStats(edges.astype(np.uint8), connectivity=8)
        long_ = np.zeros(n, bool)
        ext = np.maximum(st[:, cv2.CC_STAT_WIDTH], st[:, cv2.CC_STAT_HEIGHT])
        long_[ext >= 6 * px_per_mm] = True
        long_[0] = False
        fg |= long_[le]
    m = fg.astype(np.uint8)
    k3 = cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (3, 3))
    m = cv2.morphologyEx(m, cv2.MORPH_CLOSE, k3, iterations=max(1, int(round(px_per_mm * 0.4))))
    # fill holes (text gaps, photo content similar to the lid), but not lid enclosed by items
    # touching each other or the bed edges: a large hole that looks like lid stays open
    t_lid = max(3.0, 3.5 * lid.sigma)
    n, hl, st, _ = cv2.connectedComponentsWithStats((m == 0).astype(np.uint8), connectivity=4)
    h, w = m.shape
    if n > 1:
        idx = np.arange(1, n)
        touches = (st[1:, 0] == 0) | (st[1:, 1] == 0) | (st[1:, 0] + st[1:, 2] >= w) | (st[1:, 1] + st[1:, 3] >= h)
        lidlike = np.bincount(hl.ravel(), weights=(dist < t_lid).ravel(), minlength=n)[1:] / np.maximum(st[1:, 4], 1)
        big = st[1:, 4] > (15 * px_per_mm) ** 2
        keep_open = ~touches & big & (lidlike > 0.6)
        # ... unless the hole is a clean rectangle: white paper on the lid, of which only the
        # outline (edge / shadow line) was found
        for i in idx[keep_open]:
            x, y, cw, ch = st[i, :4]
            sub = (hl[y : y + ch, x : x + cw] == i).astype(np.uint8)
            cnts, _ = cv2.findContours(sub, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)
            c = max(cnts, key=cv2.contourArea)
            (_, _), (rw, rh), _ = cv2.minAreaRect(c)
            if cv2.contourArea(c) / max(1.0, rw * rh) > 0.93:
                keep_open[i - 1] = False
        fill = np.zeros(n, bool)
        fill[idx[~touches & ~keep_open]] = True
        m[fill[hl]] = 1
    # remove lines (hairs, scratches) and fringes
    ko = cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (max(3, int(round(px_per_mm * 1.6)) | 1),) * 2)
    m = cv2.morphologyEx(m, cv2.MORPH_OPEN, ko)
    return m, dist, all_edges


def _classify(lab: np.ndarray, lid: lidmod.Lid, r: Rect, px_per_mm: float) -> tuple[str, float]:
    """'document' if the inside is mostly plain paper (bright, neutral, flat), else 'photo'."""
    w, h = int(max(4, r.w)), int(max(4, r.h))
    src = r.corners().astype(np.float32)
    dst = np.array([[0, 0], [w - 1, 0], [w - 1, h - 1], [0, h - 1]], np.float32)
    m = cv2.getPerspectiveTransform(src, dst)
    inner = cv2.warpPerspective(lab, m, (w, h), flags=cv2.INTER_LINEAR)
    iy, ix = int(h * 0.12), int(w * 0.12)
    inner = inner[iy : h - iy, ix : w - ix]
    if inner.size == 0:
        return "photo", 0.0
    L = inner[..., 0]
    chroma = np.hypot(inner[..., 1] - 128, inner[..., 2] - 128)
    paper_level = float(np.percentile(L, 90))
    # paper: within a few levels of the brightest tenth, neutral (text between lines is blurred
    # at preview resolution, so no flatness test)
    paper = (L > paper_level - 8) & (chroma < 8)
    pw = float(paper.mean())
    big = min(r.w, r.h) / px_per_mm >= 45 and paper_level > 180
    return ("document" if pw > 0.5 and big else "photo"), pw


def _expand_to_edges(r: Rect, edges_uv: tuple[np.ndarray, np.ndarray], border_uv, ppm: float, search_mm: float = 50.0) -> Rect:
    """Grow a text block outward on each side to the nearest straight edge parallel to it
    (the paper edge), else to the image border if near, else by a default margin."""
    u, v = edges_uv
    cu = r.cx * math.cos(r.phi) + r.cy * math.sin(r.phi)
    cv_ = -r.cx * math.sin(r.phi) + r.cy * math.cos(r.phi)
    lim = [cu - r.w / 2, cu + r.w / 2, cv_ - r.h / 2, cv_ + r.h / 2]
    new = list(lim)
    smax = search_mm * ppm
    for k in range(4):
        along, across = (v, u) if k < 2 else (u, v)
        lo, hi = (lim[2], lim[3]) if k < 2 else (lim[0], lim[1])
        sign = -1 if k in (0, 2) else 1
        span = hi - lo
        sel = (along > lo) & (along < hi)
        off = (across[sel] - lim[k]) * sign
        off = off[(off > 2 * ppm) & (off < smax)]
        found = None
        if off.size:
            hist = np.bincount(np.round(off).astype(np.int64), minlength=int(smax) + 2).astype(np.float64)
            hist = hist[:-1] + hist[1:]  # lines straddling two bins
            idx = np.nonzero(hist >= 0.5 * span)[0]
            if idx.size:
                found = float(idx[0]) + 0.5
        if found is None:
            bdist = border_uv[k] * sign - lim[k] * sign
            found = bdist if 0 <= bdist < smax else 10 * ppm
        new[k] = lim[k] + sign * found
    w, h = new[1] - new[0], new[3] - new[2]
    cu, cv_ = (new[0] + new[1]) / 2, (new[2] + new[3]) / 2
    cx = cu * math.cos(r.phi) - cv_ * math.sin(r.phi)
    cy = cu * math.sin(r.phi) + cv_ * math.cos(r.phi)
    return Rect(cx, cy, w, h, r.phi)


def _text_documents(lab: np.ndarray, edges: np.ndarray, ppm: float, items: list[dict]) -> list[Rect]:
    """Documents whose paper looks like the lid: only the text is foreground. Text blocks (dense
    small dark structures) not inside a found document become documents, grown to the paper
    edges."""
    L = lab[..., 0]
    k = int(ppm * 8) | 1
    dens = cv2.boxFilter(lidmod._ink_mask(L, ppm).astype(np.float32), -1, (k, k))
    text = (dens > 0.12).astype(np.uint8)
    text = cv2.morphologyEx(text, cv2.MORPH_CLOSE, cv2.getStructuringElement(cv2.MORPH_RECT, (int(ppm * 12) | 1,) * 2))
    n, lab_, st, cen = cv2.connectedComponentsWithStats(text, connectivity=8)
    out = []
    h, w = L.shape
    ys, xs = np.nonzero(edges)
    for i in range(1, n):
        if st[i, cv2.CC_STAT_AREA] < (30 * ppm) ** 2:
            continue
        c = cen[i]
        if any(it["kind"] == "document" and cv2.pointPolygonTest(it["rect"].corners().astype(np.float32).reshape(-1, 1, 2), (float(c[0]), float(c[1])), False) >= 0 for it in items):
            continue
        # text blocks inside a photo are part of the photo
        if any(cv2.pointPolygonTest(it["rect"].corners().astype(np.float32).reshape(-1, 1, 2), (float(c[0]), float(c[1])), False) >= 0
               and it["rect"].area > 1.5 * st[i, cv2.CC_STAT_AREA] for it in items):
            continue
        pts = np.column_stack(np.nonzero(lab_ == i)[::-1]).astype(np.float32)
        r = rect_from_min_area(pts)
        e1 = (math.cos(r.phi), math.sin(r.phi))
        u = xs * e1[0] + ys * e1[1]
        v = -xs * e1[1] + ys * e1[0]
        corners = np.array([[0, 0], [w, 0], [w, h], [0, h]], np.float64)
        cu = corners @ np.array(e1)
        cvv = corners @ np.array([-e1[1], e1[0]])
        border_uv = (cu.min(), cu.max(), cvv.min(), cvv.max())
        out.append(_expand_to_edges(r, (u, v), border_uv, ppm))
    return out


def analyse(img: np.ndarray, dpi: float = 75.0, background: np.ndarray | None = None) -> tuple[list[dict], tuple[int, int], float]:
    """Find items. Returns (items, (w, h) of the analysis image, scale analysis/input).

    Each item: {"rect": Rect (analysis pixels), "kind", "conf", "fill", "split", "cut", "small", "paper"}.
    """
    h0, w0 = img.shape[:2]
    scale = min(1.0, ANALYSIS_DPI * 1.34 / max(dpi, 1.0))  # work at <= ~100 dpi
    if scale < 1.0:
        img = cv2.resize(img, (max(1, int(w0 * scale)), max(1, int(h0 * scale))), interpolation=cv2.INTER_AREA)
    adpi = dpi * scale
    ppm = adpi / 25.4
    h, w = img.shape[:2]
    lab = lidmod.to_lab(img)
    if background is not None:
        lid = lidmod.from_background(background, (h, w))
        # the difference of two noisy scans is noisier than either; lamp drift between the two
        # scans shifts the level a little: compensate with the median offset of lid-like pixels
        diff = lab[..., 0] - lid.L
        near = np.abs(diff) < 8
        if near.mean() > 0.2:
            lid.L = lid.L + float(np.median(diff[near]))
        lid.sigma = max(0.5, lid.sigma * 1.5)
        lo = max(8.0, 10 * lid.sigma)
        bg_edges = cv2.Canny(np.clip(lid.L, 0, 255).astype(np.uint8), lo * 0.7, 2.5 * lo * 0.7, L2gradient=True) > 0
    else:
        lid = lidmod.estimate(lab, ppm)
    log(f"detect: {w0}x{h0} @ {dpi:g} dpi, analysis {w}x{h}; lid L {lid.level:.1f} sigma {lid.sigma:.2f}")
    mask, dist, edges = foreground(lab, lid, ppm, bg_edges if background is not None else None)
    min_area = (6 * ppm) ** 2  # 6 x 6 mm
    n, labels, stats, _ = cv2.connectedComponentsWithStats(mask, connectivity=8)
    items: list[dict] = []
    for i in range(1, n):
        if stats[i, cv2.CC_STAT_AREA] < min_area:
            continue
        x, y, cw, ch = stats[i, :4]
        sub = (labels[y : y + ch, x : x + cw] == i).astype(np.uint8)
        sub = cv2.copyMakeBorder(sub, 1, 1, 1, 1, cv2.BORDER_CONSTANT, value=0)
        ex = cv2.copyMakeBorder(edges[y : y + ch, x : x + cw].astype(np.uint8), 1, 1, 1, 1, cv2.BORDER_CONSTANT, value=0) > 0

        def classify(rr: Rect, ox=x - 1, oy=y - 1) -> str:
            return _classify(lab, lid, Rect(rr.cx + ox, rr.cy + oy, rr.w, rr.h, rr.phi), ppm)[0]

        lx = cv2.copyMakeBorder(lab[y : y + ch, x : x + cw, 0], 1, 1, 1, 1, cv2.BORDER_REPLICATE)
        ctx = {"ppm": ppm, "min_area": min_area, "edges": ex, "classify": classify, "L": lx,
               "ox": x - 1, "oy": y - 1, "shape": (w, h)}
        for r, fill, split in _fit_component(sub, ctx):
            r = Rect(r.cx + x - 1, r.cy + y - 1, r.w, r.h, r.phi)
            if min(r.w, r.h) < 3 * ppm:
                continue  # a line, not an item
            items.append({"rect": r, "fill": float(fill), "split": bool(split)})
    for it in items:
        it["kind"], it["paper"] = _classify(lab, lid, it["rect"], ppm)
    try:
        docs = _text_documents(lab, edges, ppm, items)
    except Exception as e:  # pragma: no cover - never fail detection because of the fallback
        log(f"detect: text block search failed ({e})")
        docs = []
    for r in docs:
        poly = r.corners().astype(np.float32).reshape(-1, 1, 2)
        items = [it for it in items if cv2.pointPolygonTest(poly, (float(it["rect"].cx), float(it["rect"].cy)), False) < 0
                 and cv2.intersectConvexConvex(poly.reshape(-1, 2), it["rect"].corners().astype(np.float32))[0] < 0.5 * it["rect"].area]
        items.append({"rect": r, "fill": 0.85, "split": False, "kind": "document", "paper": 1.0, "text_block": True})
        log("detect: document from a text block (paper as bright as the lid)")
    for it in items:
        r = it["rect"]
        c = r.corners()
        it["small"] = bool(min(r.w, r.h) / ppm < SMALL_MM)
        it["cut"] = bool(c[:, 0].min() < 1.5 or c[:, 1].min() < 1.5 or c[:, 0].max() > w - 2.5 or c[:, 1].max() > h - 2.5)
        conf = 0.45 + 0.55 * float(np.clip((it["fill"] - 0.8) / 0.17, 0, 1))
        if it["split"]:
            conf *= 0.85
        if it["cut"]:
            conf *= 0.8  # may be incomplete (or something lying at the edge, like a note)
        if it.get("text_block"):
            conf = min(conf, 0.6)
        if it["small"]:
            conf = min(conf, 0.3)
        it["conf"] = conf
        it["minor"] = it["small"] or (it["cut"] and min(r.w, r.h) < 25 * ppm)
        if it["minor"]:
            it["conf"] = min(it["conf"], 0.3)
    return items, (w, h), scale


def detect(img: np.ndarray, dpi: float = 75.0, background: np.ndarray | None = None) -> dict:
    items, (w, h), _ = analyse(img, dpi, background)
    regions = []
    for it in items:
        r = it["rect"]
        fr = r.corners() / np.array([w, h])
        regions.append(
            {
                "kind": it["kind"],
                "corners": [[round(float(np.clip(px, 0, 1)), 5), round(float(np.clip(py, 0, 1)), 5)] for px, py in fr],
                "angle": round(-math.degrees(r.phi), 2),
                "confidence": round(it["conf"], 3),
            }
        )
        log(f"detect: {it['kind']} conf {it['conf']:.2f} angle {-math.degrees(r.phi):.2f} fill {it['fill']:.3f} "
            f"paper {it['paper']:.2f} split {it['split']} cut {it['cut']} small {it['small']}")
    order = sorted(range(len(regions)), key=lambda i: (round(_center(regions[i])[1] * 4), _center(regions[i])[0]))
    regions = [regions[i] for i in order]
    # sticky notes, stamps etc. do not decide the layout when there are real items
    # (also thin strips at the bed edge: the visible part of something lying mostly outside)
    main = [it for it in items if not it["minor"]] or items
    kinds = {it["kind"] for it in main}
    if not items:
        layout = "empty"
    elif kinds == {"photo"}:
        layout = "photos"
    elif kinds == {"document"} and len(main) == 1:
        layout = "document"
    else:
        layout = "mixed"
    return {"regions": regions, "layout": layout}


def _center(g: dict) -> tuple[float, float]:
    c = np.asarray(g["corners"])
    return float(c[:, 0].mean()), float(c[:, 1].mean())
