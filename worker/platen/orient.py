"""Text orientation of documents via tesseract's OSD (orientation and script detection).

Only used for documents, only 90/180/270 degree turns, only when tesseract is confident.
Optional: without tesseract (or without its `osd` data) documents keep the scanner orientation.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile

import cv2
import numpy as np

from .log import log

MIN_CONFIDENCE = 5.0  # tesseract "Orientation confidence"; sparse pages give 0.x - 3


def osd_rotation(page: np.ndarray, dpi: int, timeout: float = 30.0) -> int:
    """Clockwise rotation (0/90/180/270) that makes the text upright; 0 if unsure."""
    exe = shutil.which("tesseract")
    if not exe:
        return 0
    gray = page if page.ndim == 2 else cv2.cvtColor(page, cv2.COLOR_BGR2GRAY)
    # OSD works best around 300 dpi; never upscale
    s = min(1.0, 300.0 / max(1, dpi))
    if s < 1.0:
        gray = cv2.resize(gray, (max(1, int(gray.shape[1] * s)), max(1, int(gray.shape[0] * s))), interpolation=cv2.INTER_AREA)
    fd, tmp = tempfile.mkstemp(prefix="platen-osd-", suffix=".png")
    os.close(fd)
    try:
        cv2.imwrite(tmp, gray)
        try:
            p = subprocess.run(
                [exe, tmp, "-", "--psm", "0", "--dpi", str(int(round(dpi * s)))],
                capture_output=True, text=True, timeout=timeout,
            )
        except (subprocess.TimeoutExpired, OSError) as e:
            log(f"osd: tesseract failed ({e})")
            return 0
        out = p.stdout + "\n" + p.stderr
        rot = re.search(r"Rotate:\s*(\d+)", out)
        conf = re.search(r"Orientation confidence:\s*([\d.]+)", out)
        if not rot or not conf:
            log(f"osd: no result ({out.strip().splitlines()[-1] if out.strip() else 'empty'})")
            return 0
        r, c = int(rot.group(1)) % 360, float(conf.group(1))
        log(f"osd: rotate {r}, confidence {c:.2f}")
        if r in (90, 180, 270) and c >= MIN_CONFIDENCE:
            return r
        return 0
    finally:
        try:
            os.unlink(tmp)
        except OSError:
            pass
