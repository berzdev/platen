"""The `process` command: raw scan (PNG) -> one finished item (photo, document page or raw)."""

from __future__ import annotations

import os
from typing import Any

import cv2
import numpy as np

from . import detect, enhance, geometry, imgio, orient, refine
from . import lid as lidmod
from .log import log

KINDS = ("photo", "document", "raw")
COLORS = ("color", "gray", "bw", "original")
SMALL_MM = detect.SMALL_MM
CUT_MM = 0.6  # a corner closer than this to the scan border -> "cut"


def _reduced(img: np.ndarray, dpi: int, target: float = 75.0) -> tuple[np.ndarray, float]:
    s = min(1.0, target / float(dpi))
    if s >= 1.0:
        return img, 1.0
    h, w = img.shape[:2]
    return cv2.resize(img, (max(1, int(round(w * s))), max(1, int(round(h * s)))), interpolation=cv2.INTER_AREA), s


def _lid_color(small: np.ndarray, dpi_small: float) -> tuple[float, float, float] | None:
    try:
        lab = lidmod.to_lab(small)
        lid = lidmod.estimate(lab, dpi_small / 25.4)
        a = float(np.median(np.asarray(lid.a))) if np.ndim(lid.a) else float(lid.a)
        b = float(np.median(np.asarray(lid.b))) if np.ndim(lid.b) else float(lid.b)
        return float(lid.level), a, b
    except Exception as e:  # pragma: no cover
        log(f"lid estimate failed ({e})")
        return None


def _find_item(img: np.ndarray, dpi: int, kind: str) -> np.ndarray | None:
    """Corners (pixel-edge coordinates of img) of the main item, or None for the whole image."""
    h, w = img.shape[:2]
    items, (aw, ah), _ = detect.analyse(img, dpi)
    if not items:
        return None
    want = [it for it in items if it["kind"] == kind] or items
    best = max(want, key=lambda it: it["rect"].area)
    if best["rect"].area < 0.05 * aw * ah:
        return None
    c = best["rect"].corners() / np.array([aw, ah]) * np.array([w, h])
    return c


def _clean_lid(page: np.ndarray, lid_lab: tuple[float, float, float] | None, ppm: float) -> np.ndarray | None:
    """Mask (small scale, uint8) of lid-coloured areas connected to the page border, e.g. at
    dog-eared or rounded corners of a document. None if there is nothing to clean."""
    if lid_lab is None:
        return None
    small, s = _reduced(page, int(round(ppm * 25.4)), 100.0)
    lab = lidmod.to_lab(small, blur=1.0)
    d = np.sqrt((lab[..., 0] - lid_lab[0]) ** 2 + 4 * ((lab[..., 1] - lid_lab[1]) ** 2 + (lab[..., 2] - lid_lab[2]) ** 2))
    paper = float(np.percentile(lab[..., 0], 90))
    if abs(paper - lid_lab[0]) < 6:  # paper and lid look alike: cannot tell them apart
        return None
    lidlike = (d < 4.5).astype(np.uint8)
    h, w = lidlike.shape
    band = np.zeros_like(lidlike)
    bw = max(2, int(0.04 * min(h, w)))
    band[:bw] = band[-bw:] = 1
    band[:, :bw] = band[:, -bw:] = 1
    n, lab_ = cv2.connectedComponents(lidlike, connectivity=4)
    edge_labels = np.concatenate([lab_[0], lab_[-1], lab_[:, 0], lab_[:, -1]])
    touching = np.unique(edge_labels[edge_labels > 0])
    if touching.size == 0:
        return None
    m = np.isin(lab_, touching) & (band > 0)
    if m.sum() == 0:
        return None
    return cv2.dilate(m.astype(np.uint8), np.ones((3, 3), np.uint8))


def _tone(page: np.ndarray, kind: str, color: str, dpi: int):
    """Returns (image, mode actually used). bw returns a bool array (True = white)."""
    if color == "original":
        return page, "original"
    try:
        if kind == "document":
            if color == "color":
                return enhance.color_page(page, dpi), "color"
            if color == "gray":
                return enhance.gray_page(page, dpi), "gray"
            return enhance.bw_page(page, dpi), "bw"
        # photo / raw: faithful
        if color == "color":
            return (enhance.photo_levels(page) if kind == "photo" else page), "color"
        if color == "gray":
            return cv2.cvtColor(page, cv2.COLOR_BGR2GRAY), "gray"
        return enhance.bw_page(page, dpi), "bw"
    except Exception as e:
        log(f"tone processing '{color}' failed ({e}), saving unprocessed")
        return page, "original"


def process(*args, **kwargs) -> dict[str, Any]:
    """See _process. On failure, removes the files this call wrote."""
    written: list[str] = []
    try:
        return _process(*args, written=written, **kwargs)
    except BaseException:
        for f in written:
            try:
                os.unlink(f)
            except OSError:
                pass
        raise


def _process(
    input_path: str, output_dir: str, name: str, kind: str, dpi: int, corners: list | None = None,
    color: str = "color", rotation: int = 0, written: list[str] | None = None,
) -> dict[str, Any]:
    written = [] if written is None else written
    if kind not in KINDS:
        raise ValueError(f"invalid kind {kind!r}")
    if color not in COLORS:
        log(f"unknown color mode {color!r}, using 'color'")
        color = "color"
    if dpi <= 0:
        raise ValueError("dpi must be positive")
    rotation = int(rotation) % 360
    if rotation not in (0, 90, 180, 270):
        log(f"rotation {rotation} is not a multiple of 90, ignored")
        rotation = 0
    os.makedirs(output_dir, exist_ok=True)
    if os.sep in name or name.startswith("."):
        raise ValueError("invalid name")

    img = imgio.load(input_path)
    h, w = img.shape[:2]
    ppm = dpi / 25.4
    log(f"loaded {input_path} {w}x{h} @ {dpi} dpi, kind {kind}, color {color}")
    warnings: list[str] = []
    used = None

    if kind == "raw":
        page = img
    else:
        small, s = _reduced(img, dpi)
        lid_lab = _lid_color(small, dpi * s)
        c = None
        if corners is not None:
            try:
                c = np.clip(np.asarray(corners, dtype=np.float64).reshape(4, 2), 0.0, 1.0) * np.array([w, h])
            except Exception as e:
                raise ValueError(f"invalid corners: {e}")
        else:
            try:
                c = _find_item(small, int(round(dpi * s)), kind)
                if c is not None:
                    c = c / s
            except Exception as e:
                log(f"item search failed ({e}), using the whole scan")
                c = None
        if c is None:
            c = np.array([[0, 0], [w, 0], [w, h], [0, h]], np.float64)
            log("no item outline: using the whole scan")
        else:
            try:
                c, _ = refine.refine_corners(img, c, ppm, lid_lab)
            except Exception as e:  # never fail an item because of refinement
                log(f"refinement failed ({e}), using the given corners")
        c[:, 0] = np.clip(c[:, 0], 0, w)
        c[:, 1] = np.clip(c[:, 1], 0, h)
        used = c / np.array([w, h])
        page = refine.cut(img, c)
        del img
        side_mm = min(page.shape[:2]) / ppm
        if side_mm < SMALL_MM:
            warnings.append("small")
        border = CUT_MM * ppm
        if (c[:, 0].min() < border or c[:, 1].min() < border or c[:, 0].max() > w - border or c[:, 1].max() > h - border):
            warnings.append("cut")
        if kind == "document" and color != "original":
            try:
                angle = geometry.estimate_skew(page, max_angle=3.0)
                if abs(angle) >= 0.25:
                    log(f"deskew {angle:+.2f} deg")
                    page = geometry.rotate_small_angle(page, angle)
            except Exception as e:
                log(f"deskew failed ({e}), skipped")
        if kind == "document":
            try:
                r = orient.osd_rotation(page, dpi)
                if r:
                    log(f"text orientation: turning by {r} deg")
                    page = geometry.rotate_quarter(page, r)
            except Exception as e:
                log(f"orientation detection failed ({e}), skipped")
        if kind == "document" and color != "original":
            try:
                lid_mask = _clean_lid(page, lid_lab, ppm)
            except Exception as e:
                log(f"lid cleanup failed ({e})")
                lid_mask = None
        else:
            lid_mask = None

    out, mode = _tone(page, kind, color, dpi)
    if kind != "raw" and lid_mask is not None:
        m = cv2.resize(lid_mask, (out.shape[1], out.shape[0]), interpolation=cv2.INTER_NEAREST) > 0
        if mode == "bw":
            out[m] = True
        else:
            out[m] = 255
        log(f"lid cleanup: {m.mean() * 100:.2f} % of the page")
    if rotation:
        out = geometry.rotate_quarter(out, rotation)

    if mode == "bw":
        image = os.path.join(output_dir, f"{name}.png")
        written.append(image)
        imgio.save_bilevel_png(image, out, dpi)
        thumb_src = out.astype(np.uint8) * 255
    else:
        image = os.path.join(output_dir, f"{name}.jpg")
        written.append(image)
        imgio.save_jpeg(image, out, dpi, quality=95 if kind != "document" else 92)
        thumb_src = out
    thumb = os.path.join(output_dir, f"{name}.thumb.jpg")
    written.append(thumb)
    imgio.save_thumb(thumb, thumb_src)
    oh, ow = out.shape[:2]
    return {
        "image": os.path.abspath(image),
        "thumb": os.path.abspath(thumb),
        "width": int(ow),
        "height": int(oh),
        "dpi": int(dpi),
        "corners": None if used is None else [[round(float(x), 5), round(float(y), 5)] for x, y in used],
        "warnings": warnings,
    }
