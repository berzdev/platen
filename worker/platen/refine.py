"""Exact item edges at full resolution, and the high-quality cut.

Detection works on a 75 dpi preview, where one pixel is a third of a millimetre. At 600 dpi
the edge must be exact to a pixel: no lid may remain, and as little of the item as possible
may be lost. Each side of the region is refined on its own:

* a strip of +-3 mm across the side (central 84 % of its length, avoiding rounded corners and
  neighbours) is resampled from the full-resolution image (only the strip, never the whole
  image as float),
* the lid colour is taken from the strip's outer end; columns whose outer end is not lid
  (the region was drawn inside a photo, or a neighbour touches) are ignored,
* per column, coming from outside, the edge is the first pixel that differs from the lid;
  a thin dark line followed by brighter paper is the shadow of the paper edge and is skipped,
* a robust line fit over the columns gives the side; adjacent sides intersect in the corners,
* finally every side moves inward by a small inset (1-3 px) so no lid fringe remains.
"""

from __future__ import annotations

import math

import cv2
import numpy as np

from .log import log


def _fit_line(s: np.ndarray, e: np.ndarray) -> tuple[float, float] | None:
    """Robust e = a + b*s; None if too few points agree."""
    if s.size < 8:
        return None
    keep = np.ones(s.size, bool)
    a = b = 0.0
    for _ in range(3):
        if keep.sum() < 8:
            return None
        A = np.column_stack([np.ones(keep.sum()), s[keep]])
        (a, b), *_ = np.linalg.lstsq(A, e[keep], rcond=None)
        res = np.abs(e - (a + b * s))
        thr = max(1.5, 2.5 * float(np.median(res[keep])))
        keep = res < thr
    if keep.mean() < 0.5:
        return None
    return float(a), float(b)


def refine_corners(
    img: np.ndarray, corners: np.ndarray, ppm: float, lid_lab: tuple[float, float, float] | None = None,
    search_mm: float = 3.0, inset_px: float | None = None, fallback_inset: float = 0.3,
) -> tuple[np.ndarray, list[str]]:
    """corners: 4x2 pixel coordinates (TL, TR, BR, BL). Returns (new corners, per-side status)."""
    corners = np.asarray(corners, np.float64)
    h, w = img.shape[:2]
    centroid = corners.mean(axis=0)
    D = max(4, int(round(search_mm * ppm)))
    ds = np.arange(-D, D + 1, dtype=np.float32)
    outer_n = max(2, int(round(0.5 * ppm)))  # outermost 0.5 mm = reference lid
    shadow_max = max(2, int(round(0.8 * ppm)))
    if inset_px is None:
        inset_px = float(np.clip(ppm * 0.06, 1.0, 3.0))
    lines: list[tuple[np.ndarray, np.ndarray] | None] = []
    status = []
    for k in range(4):
        P, Q = corners[k], corners[(k + 1) % 4]
        L = float(np.linalg.norm(Q - P))
        if L < 8 * ppm:
            lines.append(None)
            status.append("short")
            continue
        d = (Q - P) / L
        n = np.array([-d[1], d[0]])
        if np.dot((P + Q) / 2 - centroid, n) < 0:
            n = -n
        N = int(min(600, max(16, L / (0.4 * ppm))))
        ss = np.linspace(0.08 * L, 0.92 * L, N).astype(np.float32)
        # pixel-edge coordinates -> OpenCV pixel centres (-0.5)
        mx = (P[0] - 0.5 + ss[None, :] * d[0] + ds[:, None] * n[0]).astype(np.float32)
        my = (P[1] - 0.5 + ss[None, :] * d[1] + ds[:, None] * n[1]).astype(np.float32)
        inside = (mx >= 0) & (mx <= w - 1) & (my >= 0) & (my <= h - 1)
        strip = cv2.remap(img, mx, my, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        lab = cv2.cvtColor(strip, cv2.COLOR_BGR2LAB).astype(np.float32)
        outer = lab[-outer_n:]
        ok_cols = inside[-outer_n:].all(axis=0)
        if ok_cols.sum() < N * 0.25:
            lines.append(None)
            status.append("edge-of-image")
            continue
        ref = np.median(outer[:, ok_cols].reshape(-1, 3), axis=0)
        if lid_lab is not None:
            dl = abs(ref[0] - lid_lab[0])
            dc = math.hypot(ref[1] - lid_lab[1], ref[2] - lid_lab[2])
            if dl > 14 or dc > 7:
                lines.append(None)
                status.append("no-lid-outside")
                continue
        sig = float(1.4826 * np.median(np.abs(outer[..., 0][:, ok_cols] - ref[0])))
        T = max(6.0, 5.0 * sig)
        dist = np.sqrt((lab[..., 0] - ref[0]) ** 2 + 4.0 * ((lab[..., 1] - ref[1]) ** 2 + (lab[..., 2] - ref[2]) ** 2))
        col_lid = np.median(dist[-outer_n:], axis=0) < T * 0.6
        fg = dist > T
        # differing from the lid: two consecutive pixels, or one pixel clearly (thin shadow line)
        fg2 = (fg & np.roll(fg, 1, axis=0)) | (dist > 2 * T)
        fg2[0] = False
        es, sv = [], []
        nd = len(ds)
        for j in range(N):
            if not (col_lid[j] and ok_cols[j]):
                continue
            col = fg2[:, j]
            idx = np.nonzero(col[: nd - outer_n])[0]
            if idx.size == 0:
                continue
            e = int(idx[-1])  # outermost pair (rows e-1, e) differing from the lid
            # sub-pixel edge: going outward from inside the item, where a pixel becomes closer
            # to the lid colour than to the item's own colour just inside. A shadow line (darker
            # than the lid) next to bright paper or dark content counts as lid this way.
            k0 = e - shadow_max - 1
            if k0 - 2 < 0:
                continue
            c_in = lab[k0 - 2 : k0 + 1, j].mean(axis=0)
            if np.sqrt(((c_in - ref) ** 2).sum()) < T:
                # the item looks like the lid at its edge (white border, glossy print darker at
                # the edge): only the shadow line of the paper edge tells where it ends
                Lc = lab[k0 : e + 1, j, 0]
                m = int(np.argmin(Lc))
                if Lc[m] >= ref[0] - T:
                    continue
                r = m
                while r > 0 and Lc[r] < ref[0] - T / 2:
                    r -= 1
                es.append(ds[k0 + r] + 0.5)
                sv.append(ss[j])
                continue
            seg = lab[k0 : e + 2, j]
            f = np.sqrt(((seg - c_in) ** 2).sum(axis=1)) - np.sqrt(((seg - ref) ** 2).sum(axis=1))
            pos = np.nonzero(f >= 0)[0]
            if pos.size == 0 or pos[0] == 0:
                continue
            q = int(pos[0])
            t = -f[q - 1] / max(1e-6, f[q] - f[q - 1])
            es.append(ds[k0 + q - 1] + t)
            sv.append(ss[j])
        fit = _fit_line(np.asarray(sv, np.float64), np.asarray(es, np.float64)) if len(es) >= max(8, 0.25 * N) else None
        if fit is None:
            lines.append(None)
            status.append("no-edge")
            continue
        a, b = fit
        a -= inset_px
        # line through two points (s = 0 and s = L)
        p0 = P + a * n
        p1 = P + L * d + (a + b * L) * n
        lines.append((p0, p1))
        status.append(f"{a + inset_px:+.1f}px")

    # sides that were not refined keep their original line; where there is lid outside but no
    # clear edge, move it inward by the uncertainty of a 75 dpi detection (better lose 0.3 mm
    # of the item than keep a strip of lid)
    full = []
    for k in range(4):
        if lines[k] is None:
            P, Q = corners[k], corners[(k + 1) % 4]
            if status[k] == "no-edge":
                d = (Q - P) / max(1e-9, np.linalg.norm(Q - P))
                n = np.array([-d[1], d[0]])
                if np.dot((P + Q) / 2 - centroid, n) < 0:
                    n = -n
                P, Q = P - fallback_inset * ppm * n, Q - fallback_inset * ppm * n
            full.append((P, Q))
        else:
            full.append(lines[k])
    out = corners.copy()
    for k in range(4):
        l1, l2 = full[(k - 1) % 4], full[k]
        p = _intersect(l1, l2)
        if p is not None and np.linalg.norm(p - corners[k]) <= 2.0 * D + 2:
            out[k] = p
    log(f"refine: sides {status}")
    return out, status


def _intersect(l1, l2) -> np.ndarray | None:
    p, r = l1[0], l1[1] - l1[0]
    q, s = l2[0], l2[1] - l2[0]
    den = r[0] * s[1] - r[1] * s[0]
    if abs(den) < 1e-9:
        return None
    t = ((q[0] - p[0]) * s[1] - (q[1] - p[1]) * s[0]) / den
    return p + t * r


def cut(img: np.ndarray, corners: np.ndarray, interpolation: int = cv2.INTER_LANCZOS4) -> np.ndarray:
    """Cut the quadrilateral out at native resolution; TL becomes the output's top-left.

    corners: TL, TR, BR, BL in pixel-edge coordinates (pixel i spans [i, i+1), so a fraction f of
    the image is f * width). An axis-aligned rectangle is cropped without resampling; a rotated
    rectangle is one affine warp; anything else a perspective warp.
    """
    c = np.asarray(corners, np.float64)
    tl, tr, br, bl = c
    out_w = max(1, int(round((np.linalg.norm(tr - tl) + np.linalg.norm(br - bl)) / 2)))
    out_h = max(1, int(round((np.linalg.norm(bl - tl) + np.linalg.norm(br - tr)) / 2)))
    h, w = img.shape[:2]
    if (abs(tr[1] - tl[1]) < 0.35 and abs(bl[0] - tl[0]) < 0.35 and abs(br[0] - tr[0]) < 0.35 and abs(br[1] - bl[1]) < 0.35
            and tr[0] > tl[0] and bl[1] > tl[1]):
        x0, y0 = max(0, int(round(tl[0]))), max(0, int(round(tl[1])))
        return img[y0 : min(h, y0 + out_h), x0 : min(w, x0 + out_w)].copy()
    # OpenCV samples at pixel centres: shift source and target points alike by half a pixel
    src = (c - 0.5).astype(np.float32)
    v1, v2 = tr - tl, bl - tl
    is_rect = (abs(np.dot(v1, v2)) / max(1e-9, np.linalg.norm(v1) * np.linalg.norm(v2)) < 0.004
               and np.linalg.norm((tl + br) - (tr + bl)) < 1.0)
    if is_rect:
        dst3 = np.array([[0, 0], [out_w, 0], [0, out_h]], np.float32) - 0.5
        m = cv2.getAffineTransform(np.array([src[0], src[1], src[3]], np.float32), dst3)
        return cv2.warpAffine(img, m, (out_w, out_h), flags=interpolation, borderMode=cv2.BORDER_REPLICATE)
    dst = np.array([[0, 0], [out_w, 0], [out_w, out_h], [0, out_h]], np.float32) - 0.5
    m = cv2.getPerspectiveTransform(src, dst)
    return cv2.warpPerspective(img, m, (out_w, out_h), flags=interpolation, borderMode=cv2.BORDER_REPLICATE)
