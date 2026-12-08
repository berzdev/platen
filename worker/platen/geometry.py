"""Deskew and quarter turns (from folio's worker)."""

from __future__ import annotations

import cv2
import numpy as np


def _binarize_small(gray_small: np.ndarray) -> np.ndarray:
    """Ink mask (255 = ink) of a small grayscale image."""
    th = cv2.adaptiveThreshold(gray_small, 255, cv2.ADAPTIVE_THRESH_MEAN_C, cv2.THRESH_BINARY_INV, 25, 15)
    return th


def estimate_skew(img: np.ndarray, max_angle: float = 5.0) -> float:
    """Correction angle in degrees for rotate_small_angle() (OpenCV sign convention), within +-max_angle.

    Projection-profile method: rotate the ink mask over candidate angles and pick the one
    where the horizontal row sums are most peaked (text lines align with pixel rows).
    """
    gray = img if img.ndim == 2 else cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    h, w = gray.shape
    scale = min(1.0, 1000.0 / max(h, w))
    small = cv2.resize(gray, (max(1, int(w * scale)), max(1, int(h * scale))), interpolation=cv2.INTER_AREA)
    ink = _binarize_small(small)
    # ignore a margin so page edges/shadows do not dominate
    mh, mw = ink.shape
    ink = ink[int(mh * 0.05) : int(mh * 0.95), int(mw * 0.05) : int(mw * 0.95)]
    if ink.size == 0 or ink.mean() < 1.0:  # (almost) no ink
        return 0.0
    ch, cw = ink.shape
    center = (cw / 2.0, ch / 2.0)

    # evaluate only the central part of the rotated mask: near the borders, rotation moves ink
    # (and dark page-edge strips) in and out of the frame, which biases the score towards the
    # largest angle
    ry0, ry1 = int(ch * 0.12), int(ch * 0.88)
    rx0, rx1 = int(cw * 0.12), int(cw * 0.88)

    def sharpness(angle: float) -> float:
        m = cv2.getRotationMatrix2D(center, angle, 1.0)
        r = cv2.warpAffine(ink, m, (cw, ch), flags=cv2.INTER_NEAREST, borderValue=0)
        prof = r[ry0:ry1, rx0:rx1].sum(axis=1, dtype=np.float64)
        return float(np.sum(np.diff(prof) ** 2))

    coarse = np.arange(-max_angle, max_angle + 1e-9, 0.5)
    scores = [sharpness(a) for a in coarse]
    best = float(coarse[int(np.argmax(scores))])
    fine = np.arange(best - 0.5, best + 0.5 + 1e-9, 0.1)
    scores = [sharpness(a) for a in fine]
    best = float(fine[int(np.argmax(scores))])
    base = sharpness(0.0)
    if base > 0 and max(scores) < base * 1.02:  # no clear improvement -> leave it
        return 0.0
    return round(float(np.clip(best, -max_angle, max_angle)), 2)


def rotate_small_angle(img: np.ndarray, angle: float) -> np.ndarray:
    """Rotate by `angle` degrees (OpenCV convention, positive = counter-clockwise) with white fill."""
    if abs(angle) < 0.05:
        return img
    h, w = img.shape[:2]
    m = cv2.getRotationMatrix2D((w / 2.0, h / 2.0), angle, 1.0)
    fill = 255 if img.ndim == 2 else (255, 255, 255)
    return cv2.warpAffine(img, m, (w, h), flags=cv2.INTER_CUBIC, borderMode=cv2.BORDER_CONSTANT, borderValue=fill)


def rotate_quarter(img: np.ndarray, degrees: int) -> np.ndarray:
    d = int(degrees) % 360
    if d == 90:
        return cv2.rotate(img, cv2.ROTATE_90_CLOCKWISE)
    if d == 180:
        return cv2.rotate(img, cv2.ROTATE_180)
    if d == 270:
        return cv2.rotate(img, cv2.ROTATE_90_COUNTERCLOCKWISE)
    return img
