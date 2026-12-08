"""Image loading and saving (JPEG 4:4:4 / 1-bit PNG with DPI metadata)."""

from __future__ import annotations

import os

import cv2
import numpy as np

from .log import log

try:  # Pillow is a dependency of img2pdf, so it is normally present.
    from PIL import Image

    HAVE_PIL = True
except Exception:  # pragma: no cover - exercised only without Pillow
    HAVE_PIL = False


def load(path: str) -> np.ndarray:
    """Load an image as BGR uint8. Raises ValueError if unreadable."""
    data = np.fromfile(path, dtype=np.uint8)
    img = cv2.imdecode(data, cv2.IMREAD_COLOR) if data.size else None
    if img is None:
        raise ValueError(f"cannot decode image: {path}")
    return img


def _write_atomic(path: str, write) -> None:
    """Call write(tmp_path), then rename to path; never leaves the .tmp file behind."""
    tmp = path + ".tmp"
    try:
        write(tmp)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def _write_bytes(data: bytes):
    def write(tmp: str) -> None:
        with open(tmp, "wb") as f:
            f.write(data)

    return write


def save_jpeg(path: str, img: np.ndarray, dpi: int, quality: int = 92) -> None:
    """Save BGR or gray image as JPEG with 4:4:4 chroma (sharp colored text) and DPI."""
    if HAVE_PIL:
        if img.ndim == 2:
            pil = Image.fromarray(img, mode="L")
        else:
            pil = Image.fromarray(cv2.cvtColor(img, cv2.COLOR_BGR2RGB), mode="RGB")

        def write(tmp: str) -> None:
            opts = dict(format="JPEG", quality=quality, subsampling=0, dpi=(dpi, dpi))
            try:
                pil.save(tmp, optimize=True, **opts)
            except OSError as e:  # very detailed images: "Suspension not allowed here"
                log(f"JPEG optimize failed ({e}), saving without it")
                pil.save(tmp, **opts)

        _write_atomic(path, write)
    else:  # pragma: no cover
        params = [cv2.IMWRITE_JPEG_QUALITY, quality, cv2.IMWRITE_JPEG_OPTIMIZE, 1]
        if hasattr(cv2, "IMWRITE_JPEG_SAMPLING_FACTOR"):
            params += [cv2.IMWRITE_JPEG_SAMPLING_FACTOR, cv2.IMWRITE_JPEG_SAMPLING_FACTOR_444]
        ok, buf = cv2.imencode(".jpg", img, params)
        if not ok:
            raise ValueError("JPEG encoding failed")
        b = bytearray(buf.tobytes())
        i = b.find(b"JFIF\x00")
        if i > 0:  # patch JFIF density: units=1 (dpi), X, Y
            b[i + 7] = 1
            b[i + 8 : i + 12] = int(dpi).to_bytes(2, "big") * 2
        _write_atomic(path, _write_bytes(bytes(b)))


def save_bilevel_png(path: str, mask_white: np.ndarray, dpi: int) -> None:
    """Save a boolean/uint8 image (nonzero = white paper) as a 1-bit PNG with DPI."""
    white = mask_white > 0
    if HAVE_PIL:
        pil = Image.fromarray(white.astype(np.uint8) * 255, mode="L").convert("1", dither=Image.Dither.NONE)
        _write_atomic(path, lambda tmp: pil.save(tmp, format="PNG", optimize=True, dpi=(dpi, dpi)))
    else:  # pragma: no cover
        ok, buf = cv2.imencode(".png", white.astype(np.uint8) * 255, [cv2.IMWRITE_PNG_BILEVEL, 1])
        if not ok:
            raise ValueError("PNG encoding failed")
        _write_atomic(path, _write_bytes(buf.tobytes()))


def save_thumb(path: str, img: np.ndarray, width: int = 400) -> None:
    """Thumbnail `width` px wide, at most 2 * width tall (odd strips), never upscaled."""
    h, w = img.shape[:2]
    scale = min(1.0, width / float(w), 2 * width / float(h))
    small = cv2.resize(img, (max(1, int(round(w * scale))), max(1, int(round(h * scale)))), interpolation=cv2.INTER_AREA)
    ok, buf = cv2.imencode(".jpg", small, [cv2.IMWRITE_JPEG_QUALITY, 82])
    if not ok:
        raise ValueError("thumbnail encoding failed")
    _write_atomic(path, _write_bytes(buf.tobytes()))
