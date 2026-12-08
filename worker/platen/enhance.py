"""Tone processing: color / gray / bw for documents, mild levels for photos.

Adapted from folio's worker. Full-resolution images are never converted to float as a whole
(a 1200 dpi A4 page is 140 MP): gains are computed on a small copy and applied in bands of
rows, global tone curves are lookup tables.
"""

from __future__ import annotations

import cv2
import numpy as np

from .log import log

BAND = 512  # rows per band for per-pixel float work


def _small(img: np.ndarray, width: int) -> np.ndarray:
    h, w = img.shape[:2]
    s = min(1.0, width / float(max(h, w)))
    return cv2.resize(img, (max(1, int(w * s)), max(1, int(h * s))), interpolation=cv2.INTER_AREA)


def background(gray_small: np.ndarray) -> np.ndarray:
    """Paper/illumination level per pixel (float32) of a small (<= 512 px) gray image."""
    small = gray_small
    k = max(3, int(max(small.shape) / 40) | 1)
    bg = cv2.dilate(small, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (k, k)))  # remove text
    bg = cv2.medianBlur(bg, (k * 2 + 1) if k * 2 + 1 <= 255 else 255)
    bg = cv2.GaussianBlur(bg.astype(np.float32), (0, 0), sigmaX=k)
    # pictures/dark areas would make the background dark and get blown out; limit the gain
    paper = float(np.percentile(bg, 95))
    return np.maximum(bg, paper * 0.55)


def apply_gain(img: np.ndarray, gain_small: np.ndarray) -> np.ndarray:
    """img * gain (gain given at low resolution, upsampled per band). uint8 in, uint8 out."""
    h, w = img.shape[:2]
    gh, gw = gain_small.shape
    out = np.empty_like(img)
    sy = gh / float(h)
    for y0 in range(0, h, BAND):
        y1 = min(h, y0 + BAND)
        # rows of the small gain map covering this band (+1 for interpolation)
        g0 = max(0, int(y0 * sy) - 1)
        g1 = min(gh, int(np.ceil(y1 * sy)) + 2)
        # map band rows to gain rows with the same geometry as a full resize would use
        ys = ((np.arange(y0, y1, dtype=np.float32) + 0.5) * sy - 0.5) - g0
        xs = (np.arange(w, dtype=np.float32) + 0.5) * (gw / float(w)) - 0.5
        mx, my = np.meshgrid(xs, ys)
        g = cv2.remap(gain_small[g0:g1].astype(np.float32), mx, my, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
        band = img[y0:y1].astype(np.float32)
        band *= g[:, :, None] if img.ndim == 3 else g
        out[y0:y1] = np.clip(band, 0, 255).astype(np.uint8)
    return out


def normalize_illumination(img: np.ndarray, target: float = 245.0) -> np.ndarray:
    """Make the paper uniformly bright: divide by the estimated background."""
    small = _small(img, 512)
    gray = small if small.ndim == 2 else cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
    bg = background(gray)
    return apply_gain(img, target / np.maximum(bg, 1.0))


def white_balance(img: np.ndarray) -> np.ndarray:
    """Scale channels so the paper (brightest, unsaturated pixels) becomes neutral (LUT per channel)."""
    small = _small(img, 400)
    gray = cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
    sel = gray >= np.percentile(gray, 75)
    if sel.sum() < 50:
        return img
    means = np.maximum(small[sel].reshape(-1, 3).mean(axis=0), 1.0)
    gains = np.clip(means.mean() / means, 0.8, 1.25)
    x = np.arange(256, dtype=np.float32)
    luts = [np.clip(x * g, 0, 255).astype(np.uint8) for g in gains]
    chans = cv2.split(img)
    return cv2.merge([cv2.LUT(c, l) for c, l in zip(chans, luts)])


def levels(img: np.ndarray, black_pct: float = 0.5, white_level: float = 250.0) -> np.ndarray:
    """Document levels: darkest ink to near-black, paper to white, slight gamma (LUT)."""
    gray = img if img.ndim == 2 else cv2.cvtColor(_small(img, 400), cv2.COLOR_BGR2GRAY)
    small = _small(gray, 400)
    lo = float(np.percentile(small, black_pct))
    hi = float(np.percentile(small, 90))
    hi = max(hi, lo + 40.0)
    lo = min(lo, 60.0)  # do not crush mid-tones on pages without real black
    x = np.arange(256, dtype=np.float32)
    y = np.clip((x - lo) / (hi - lo), 0, 1) ** 1.1 * white_level
    y = np.clip(np.where(x >= hi, np.maximum(y, 252), y), 0, 255)
    return cv2.LUT(img, y.astype(np.uint8))


def unsharp(img: np.ndarray, amount: float = 0.5, sigma: float = 1.0) -> np.ndarray:
    blur = cv2.GaussianBlur(img, (0, 0), sigma)
    return cv2.addWeighted(img, 1 + amount, blur, -amount, 0)


def color_page(img: np.ndarray, dpi: int) -> np.ndarray:
    out = normalize_illumination(img)
    out = white_balance(out)
    out = levels(out)
    return unsharp(out, 0.5, max(0.6, dpi / 300.0))


def gray_page(img: np.ndarray, dpi: int) -> np.ndarray:
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY) if img.ndim == 3 else img
    out = normalize_illumination(gray)
    out = levels(out)
    return unsharp(out, 0.5, max(0.6, dpi / 300.0))


def sauvola(gray: np.ndarray, window: int, k: float = 0.2, r: float = 128.0) -> np.ndarray:
    """Sauvola threshold in bands of rows; returns bool mask True = paper (white)."""
    h, w = gray.shape
    pad = window // 2 + 1
    out = np.empty((h, w), bool)
    for y0 in range(0, h, BAND):
        y1 = min(h, y0 + BAND)
        a0, a1 = max(0, y0 - pad), min(h, y1 + pad)
        g = gray[a0:a1].astype(np.float32)
        mean = cv2.boxFilter(g, -1, (window, window), borderType=cv2.BORDER_REPLICATE)
        sq = cv2.boxFilter(g * g, -1, (window, window), borderType=cv2.BORDER_REPLICATE)
        std = np.sqrt(np.maximum(sq - mean * mean, 0))
        t = mean * (1 + k * (std / r - 1))
        out[y0:y1] = (g > t)[y0 - a0 : y0 - a0 + (y1 - y0)]
    return out


def bw_page(img: np.ndarray, dpi: int) -> np.ndarray:
    """Adaptive binarisation for text. Returns bool array, True = white paper."""
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY) if img.ndim == 3 else img
    gray = normalize_illumination(gray)
    gray = cv2.GaussianBlur(gray, (3, 3), 0)  # suppress sensor noise before thresholding
    window = max(15, int(dpi / 6) | 1)  # ~4 mm neighbourhood
    white = sauvola(gray, window, k=0.2)
    white |= gray > 200  # uniform paper: Sauvola is noisy where std ~ 0
    white &= gray >= 110  # large dark areas (logos, photos): Sauvola would hollow them out
    # remove speckles: tiny ink components
    ink = (~white).astype(np.uint8)
    n, labels, stats, _ = cv2.connectedComponentsWithStats(ink, connectivity=8)
    min_area = max(4, int((dpi / 300.0) ** 2 * 6))
    small = np.where(stats[1:, cv2.CC_STAT_AREA] < min_area)[0] + 1
    if small.size:
        lut = np.zeros(n, dtype=bool)
        lut[small] = True
        white[lut[labels]] = True
    log(f"bw: window {window}, removed {small.size} speckles")
    return white


def photo_levels(img: np.ndarray, max_gain: float = 1.12) -> np.ndarray:
    """Mild auto-levels for photos: one linear curve for all channels (no hue shift), only when
    the print clearly does not use the full range (faded prints), gain capped."""
    small = _small(img, 600)
    gray = small if small.ndim == 2 else cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
    lo = float(np.percentile(gray, 0.3))
    hi = float(np.percentile(gray, 99.7))
    b = min(max(0.0, lo - 4.0), 30.0)  # black point: keep a little headroom
    wpt = max(hi + 3.0, 225.0)  # white point: never brighter than the print's whites
    gain = 255.0 / max(1.0, wpt - b)
    if gain > max_gain:
        gain = max_gain
        b = min(b, max(0.0, wpt - 255.0 / gain))
    if gain < 1.01 and b < 2:
        return img
    x = np.arange(256, dtype=np.float32)
    lut = np.clip((x - b) * gain, 0, 255).astype(np.uint8)
    log(f"photo levels: black {b:.0f}, gain {gain:.3f}")
    return cv2.LUT(img, lut)
