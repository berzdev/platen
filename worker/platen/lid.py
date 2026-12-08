"""Model of the scanner lid (the background of every flatbed scan).

The inside of the lid is a near-white, neutral, very flat surface: on a Canon LiDE 400 at
75 dpi it scans as gray ~233 with a noise sigma of ~0.7, with columns that are a few levels
darker at the far left/right (CIS sensor ends) and faint column stripes. Anything that is not
lid is an item (or dust).

The model is: a global lid color (Lab) plus separable column and row deviations of L, all
estimated from pixels that look like lid. With `background` (a preview of the empty bed) the
model is that image itself, per pixel.
"""

from __future__ import annotations

from dataclasses import dataclass

import cv2
import numpy as np

from .log import log


@dataclass
class Lid:
    L: np.ndarray  # float32 HxW, expected lid lightness (OpenCV 8-bit Lab scale, 0..255)
    a: np.ndarray | float  # lid chroma (a, b in 0..255 with 128 = neutral); arrays with background
    b: np.ndarray | float
    sigma: float  # noise sigma of L (after the light blur used for analysis)
    level: float  # median lid lightness (for logging and classification)


def to_lab(img_bgr: np.ndarray, blur: float = 0.8) -> np.ndarray:
    """Float32 Lab (OpenCV 8-bit scale) of a lightly blurred copy (suppresses sensor noise)."""
    b = cv2.GaussianBlur(img_bgr, (0, 0), blur) if blur else img_bgr
    return cv2.cvtColor(b, cv2.COLOR_BGR2LAB).astype(np.float32)


def _ink_mask(L: np.ndarray, px_per_mm: float) -> np.ndarray:
    """Small dark structures (text) via black-hat morphology."""
    k = max(3, int(round(px_per_mm * 2.5)) | 1)
    bh = cv2.morphologyEx(np.clip(L, 0, 255).astype(np.uint8), cv2.MORPH_BLACKHAT, cv2.getStructuringElement(cv2.MORPH_RECT, (k, k)))
    return bh > 18


def _mode(values: np.ndarray) -> float:
    hist = np.bincount(np.clip(values, 0, 255).astype(np.int32), minlength=256).astype(np.float32)
    hist = np.convolve(hist, np.ones(3) / 3.0, mode="same")
    return float(np.argmax(hist))


def estimate(lab: np.ndarray, px_per_mm: float) -> Lid:
    """Estimate the lid from an image that shows (some) lid."""
    L, A, B = lab[..., 0], lab[..., 1], lab[..., 2]
    chroma = np.hypot(A - 128.0, B - 128.0)
    bright = (chroma < 12) & (L > 150)
    vals = L[bright] if bright.sum() > 500 else L.ravel()
    # A document can cover most of the bed: then the most frequent near-white level may be the
    # paper. Candidates are all clear peaks of the near-white histogram; the lid is the most
    # frequent one without text around it.
    hist = np.bincount(np.clip(vals, 0, 255).astype(np.int32), minlength=256).astype(np.float64)
    sm = np.convolve(hist, np.ones(3) / 3.0, mode="same")
    peaks = [i for i in range(1, 255) if sm[i] >= sm[i - 1] and sm[i] > sm[i + 1] and sm[i] * 3 > 0.015 * vals.size and i >= 215]
    peaks = sorted(peaks, key=lambda i: -sm[i])
    # merge peaks closer than 5 levels (keep the stronger)
    merged: list[int] = []
    for p in peaks:
        if all(abs(p - q) > 4 for q in merged):
            merged.append(p)
    m1 = float(merged[0]) if merged else _mode(vals)
    if len(merged) > 1:
        # text = a high density of small dark structures (a single shadow line is not)
        k = int(px_per_mm * 8) | 1
        dens = cv2.boxFilter(_ink_mask(L, px_per_mm).astype(np.float32), -1, (k, k))
        ink = cv2.dilate((dens > 0.12).astype(np.uint8), np.ones((k, k), np.uint8)) > 0
        fr = []
        for p in merged[:4]:
            sel = bright & (np.abs(L - p) < 2.5)
            fr.append(float(ink[sel].mean()) if sel.any() else 1.0)
        log("lid: white levels " + ", ".join(f"{p} (text nearby {f:.2f})" for p, f in zip(merged, fr)))
        # switch from the most frequent level only to a clearly text-free one
        j = int(np.argmin(fr))
        if j != 0 and fr[0] >= 0.3 and fr[j] < 0.3 and fr[j] < 0.5 * fr[0]:
            m1 = float(merged[j])
    cand = bright & (np.abs(L - m1) < 6)
    if cand.sum() < 200:
        cand = np.abs(L - m1) < 6
    la = float(np.median(A[cand])) if cand.any() else 128.0
    lb = float(np.median(B[cand])) if cand.any() else 128.0
    cand &= np.hypot(A - la, B - lb) < 4
    # separable deviations: per column, then per row (on the residual)
    # the outermost few columns/rows of a CIS scan can be much darker (sensor ends, bed
    # frame): there, accept lid candidates in a wide band
    wide = bright & (L - m1 > -35) & (L - m1 < 3) & (np.hypot(A - la, B - lb) < 6)  # only darker
    edge = np.zeros(L.shape, bool)
    edge[:, :3] = edge[:, -3:] = True
    edge[:3, :] = edge[-3:, :] = True
    cand_c = cand | (wide & edge)
    resid = np.where(cand_c, L - m1, np.nan).astype(np.float32)
    colp = _robust_profile(resid, axis=0)
    resid2 = resid - colp[None, :]
    rowp = _robust_profile(resid2, axis=1)
    model = (m1 + colp[None, :] + rowp[:, None]).astype(np.float32)
    r = (L - model)[cand]
    sigma = float(1.4826 * np.median(np.abs(r - np.median(r)))) if r.size else 1.0
    sigma = max(sigma, 0.25)
    return Lid(model, la, lb, sigma, m1)


def _robust_profile(resid: np.ndarray, axis: int) -> np.ndarray:
    """Median of non-NaN values along `axis`, 0 where too few samples, lightly smoothed."""
    # vectorised NaN-aware median: NaNs sort to the end
    srt = np.sort(resid, axis=axis)
    cnt = np.sum(~np.isnan(resid), axis=axis)
    if np.all(cnt == 0):
        return np.zeros(resid.shape[1 - axis], np.float32)
    idx = np.maximum(cnt - 1, 0) // 2
    if axis == 0:
        med = srt[idx, np.arange(srt.shape[1])]
    else:
        med = srt[np.arange(srt.shape[0]), idx]
    med = np.where(cnt >= 15, med, np.nan).astype(np.float32)
    # fill gaps by interpolation, then median-smooth (stripes are a few px wide: keep them)
    idx = np.arange(med.size)
    ok = ~np.isnan(med)
    if ok.sum() == 0:
        return np.zeros_like(med)
    med = np.interp(idx, idx[ok], med[ok]).astype(np.float32)
    return np.clip(med, -40, 10)


def from_background(bg_bgr: np.ndarray, shape: tuple[int, int]) -> Lid:
    """Per-pixel lid model from a preview of the empty bed."""
    h, w = shape
    if bg_bgr.shape[:2] != (h, w):
        bg_bgr = cv2.resize(bg_bgr, (w, h), interpolation=cv2.INTER_AREA)
    lab = to_lab(bg_bgr)  # same blur as the scan: edges of things on both cancel
    L = lab[..., 0]
    level = _mode(L.ravel())
    sm = cv2.GaussianBlur(L, (0, 0), 3)
    sigma = float(1.4826 * np.median(np.abs(L - sm)))
    return Lid(L.copy(), lab[..., 1].copy(), lab[..., 2].copy(), max(sigma, 0.35), level)


def distance(lab: np.ndarray, lid: Lid, chroma_weight: float = 2.0) -> np.ndarray:
    """How different from the lid each pixel is (float32, ~ L units)."""
    dl = lab[..., 0] - lid.L
    da = lab[..., 1] - lid.a
    db = lab[..., 2] - lid.b
    return np.sqrt(dl * dl + (chroma_weight**2) * (da * da + db * db)).astype(np.float32)
