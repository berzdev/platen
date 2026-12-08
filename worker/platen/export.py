"""The `export-pdf` command: items -> PDF (lossless image embedding), optional OCR.

Adapted from folio's worker. Each page is sized from its image's DPI, so photos and document
pages of different sizes and resolutions mix correctly.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

from .log import log


class MissingDependency(RuntimeError):
    pass


OCR_TMP_PREFIX = "platen-ocr-"
STALE_AGE = 24 * 3600


def _ocr_tmp_base() -> str | None:
    for d in (os.environ.get("PLATEN_OCR_TMP"), "/var/tmp"):
        if d and os.path.isdir(d) and os.access(d, os.W_OK):
            return d
    return None  # tempfile default


def _remove_stale_ocr_dirs() -> None:
    """Remove OCR work dirs older than a day: left behind when an export was killed (SIGKILL)."""
    base = _ocr_tmp_base() or tempfile.gettempdir()
    try:
        names = [n for n in os.listdir(base) if n.startswith(OCR_TMP_PREFIX)]
    except OSError:
        return
    for name in names:
        path = os.path.join(base, name)
        try:
            if time.time() - os.lstat(path).st_mtime > STALE_AGE and os.path.isdir(path):
                shutil.rmtree(path, ignore_errors=True)
        except OSError:
            pass


def emit(obj: dict) -> None:
    print(json.dumps(obj), flush=True)


def export_pdf(list_path: str, output: str, ocr: bool = False, languages: str = "deu+eng", title: str | None = None) -> dict:
    with open(list_path, encoding="utf-8") as f:
        pages = json.load(f)
    if not isinstance(pages, list) or not pages or not all(isinstance(p, str) for p in pages):
        raise ValueError("page list must be a non-empty JSON array of file paths")
    missing = [p for p in pages if not os.path.isfile(p)]
    if missing:
        raise ValueError(f"missing page files: {missing[:3]}")

    try:
        import img2pdf
    except Exception as e:
        raise MissingDependency(f"img2pdf is not installed ({e})")
    if ocr and not (shutil.which("ocrmypdf") and shutil.which("tesseract")):
        raise MissingDependency("OCR requested but ocrmypdf/tesseract are not installed")

    out_dir = os.path.dirname(os.path.abspath(output)) or "."
    os.makedirs(out_dir, exist_ok=True)
    n = len(pages)
    build_share = 0.3 if ocr else 0.95
    _remove_stale_ocr_dirs()

    plain = tmp_out = work_tmp = None
    try:
        # img2pdf embeds the JPEG/PNG files as-is and honours each image's DPI (-> correct page
        # size); passing paths and an output stream keeps only one copy of the book in RAM
        emit({"progress": 0.01})
        fd, plain = tempfile.mkstemp(suffix=".pdf", dir=out_dir)
        with os.fdopen(fd, "wb") as f:
            kwargs = {"producer": "platen"}
            if title:
                kwargs["title"] = title
            img2pdf.convert(pages, outputstream=f, **kwargs)
        emit({"progress": round(build_share, 3)})
        log(f"assembled {n} pages, {os.path.getsize(plain) / 1e6:.1f} MB")

        if not ocr:
            os.replace(plain, output)
            plain = None
            return {"done": True, "output": os.path.abspath(output)}

        tmp_out = output + ".ocr.tmp.pdf"
        cmd = [
            "ocrmypdf",
            "--output-type", "pdfa",
            "--optimize", "1",
            "--skip-text",
            # no --rotate-pages: documents were turned upright by `process` already (OSD) and
            # photos must never be turned by a text heuristic
            "--language", languages,
            # OCR of 16 MP pages needs ~0.5-1 GB RAM per job; small boxes have little RAM
            "--jobs", str(max(1, min(4, os.cpu_count() or 2))),
            "--quiet",
        ]
        if title:
            cmd += ["--title", title]
        cmd += [plain, tmp_out]
        log("running " + " ".join(cmd))
        # ocrmypdf/ghostscript write large intermediates to TMPDIR. /tmp is often a small RAM disk
        # (tmpfs) that a whole book does not fit into, and Ubuntu's AppArmor profile for gs only
        # allows temp files in /tmp and /var/tmp, so prefer /var/tmp (on disk).
        work_tmp = tempfile.mkdtemp(prefix=OCR_TMP_PREFIX, dir=_ocr_tmp_base())
        env = dict(os.environ, TMPDIR=work_tmp)
        # stderr goes to a file: a pipe read only after exit would block ocrmypdf at 64 KiB
        with open(os.path.join(work_tmp, "ocrmypdf.stderr"), "w+", encoding="utf-8", errors="replace") as errf:
            proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=errf, text=True, env=env)
            # ocrmypdf has no machine-readable progress; estimate ~4 s per page and approach 0.97
            t0 = time.monotonic()
            est = max(5.0, 4.0 * n)
            while proc.poll() is None:
                time.sleep(1.0)
                frac = min(0.97, build_share + (1 - build_share) * min(1.0, (time.monotonic() - t0) / est) * 0.95)
                emit({"progress": round(frac, 3)})
            errf.seek(0)
            err = errf.read()[-65536:]
        if proc.returncode != 0:
            sys.stderr.write(err)
            # report the actual error line (e.g. "InputFileError: [Errno 122] Disk quota exceeded"),
            # not the tail of a traceback
            lines = [l.strip() for l in err.splitlines() if l.strip()]
            reason = next((l for l in reversed(lines) if "Error" in l and not l.startswith("File ")), lines[-1] if lines else "")
            raise RuntimeError(f"ocrmypdf failed (exit {proc.returncode}): {reason[:300]}")
        os.replace(tmp_out, output)
        tmp_out = None
        return {"done": True, "output": os.path.abspath(output)}
    finally:
        for f in (plain, tmp_out):
            if f:
                try:
                    os.unlink(f)
                except OSError:
                    pass
        if work_tmp:
            shutil.rmtree(work_tmp, ignore_errors=True)
