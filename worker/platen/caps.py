"""The `capabilities` command: report honestly what this machine can do."""

from __future__ import annotations

import shutil
import subprocess

from . import VERSION


def _importable(name: str) -> bool:
    try:
        __import__(name)
        return True
    except Exception:
        return False


def ocr_languages() -> list[str]:
    exe = shutil.which("tesseract")
    if not exe:
        return []
    try:
        out = subprocess.run([exe, "--list-langs"], capture_output=True, text=True, timeout=20)
    except Exception:
        return []
    langs = []
    for line in (out.stdout + "\n" + out.stderr).splitlines():
        line = line.strip()
        if not line or " " in line or line.endswith(":") or line == "osd":
            continue
        langs.append(line)
    return sorted(set(langs))


def osd_available() -> bool:
    """tesseract with the 'osd' data: text orientation of documents."""
    exe = shutil.which("tesseract")
    if not exe:
        return False
    try:
        out = subprocess.run([exe, "--list-langs"], capture_output=True, text=True, timeout=20)
    except Exception:
        return False
    return any(l.strip() == "osd" for l in (out.stdout + "\n" + out.stderr).splitlines())


def ocr_available() -> bool:
    return bool(shutil.which("ocrmypdf")) and bool(shutil.which("tesseract"))


def capabilities() -> dict:
    cv = _importable("cv2") and _importable("numpy")
    return {
        "available": cv,
        "version": VERSION,
        "ocr": ocr_available(),
        "ocr_languages": ocr_languages(),
        "osd": osd_available(),
        "img2pdf": _importable("img2pdf"),
    }
