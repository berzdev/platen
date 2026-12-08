#!/usr/bin/env python3
"""platen worker: image processing for platend.

Contract (see docs/api.md, "Worker contract"):
  platen_worker.py capabilities
  platen_worker.py detect --input preview.png --dpi 75 [--background empty.png]
  platen_worker.py process --input RAW.png --output-dir DIR --name NAME --kind photo|document|raw
                           [--corners JSON] [--color color|gray|bw|original] [--rotation 0|90|180|270] --dpi N
  platen_worker.py export-pdf --list pages.json --output OUT.pdf [--title T] [--ocr --languages deu+eng]

JSON results go to stdout, logs to stderr.
Exit codes: 0 ok, 1 error (bad input / processing failed), 2 missing dependency.
"""

import argparse
import json
import os
import sys

# Run with `python3 -I` (isolated): the script directory is not on sys.path then, so add our
# own package directory explicitly (and only that).
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))


def _fail(msg: str, code: int) -> int:
    print(json.dumps({"error": msg}), flush=True)
    print(f"[platen-worker] error: {msg}", file=sys.stderr, flush=True)
    return code


def _json_arg(value: str, what: str):
    try:
        return json.loads(value)
    except json.JSONDecodeError as e:
        raise SystemExit(_fail(f"invalid JSON for {what}: {e}", 1))


class _ArgParser(argparse.ArgumentParser):
    """Usage errors follow the contract too: {"error"} on stdout, exit 1."""

    def error(self, message):
        raise SystemExit(_fail(f"{self.prog}: {message}", 1))


def main(argv=None) -> int:
    ap = _ArgParser(prog="platen_worker.py", description="platen image processing worker")
    sub = ap.add_subparsers(dest="cmd", required=True, parser_class=_ArgParser)

    sub.add_parser("capabilities", help="report available features")

    d = sub.add_parser("detect", help="find photos / a document on a preview of the bed")
    d.add_argument("--input", required=True)
    d.add_argument("--dpi", type=float, default=75.0)
    d.add_argument("--background", help="preview of the empty bed (lid closed)")

    p = sub.add_parser("process", help="cut out and finish one item")
    p.add_argument("--input", required=True)
    p.add_argument("--output-dir", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--kind", required=True, choices=["photo", "document", "raw"])
    p.add_argument("--corners")
    p.add_argument("--color", default="color", choices=["color", "gray", "bw", "original"])
    p.add_argument("--rotation", type=int, default=0)
    p.add_argument("--dpi", type=int, required=True)

    e = sub.add_parser("export-pdf", help="assemble items into a PDF")
    e.add_argument("--list", required=True)
    e.add_argument("--output", required=True)
    e.add_argument("--ocr", action="store_true")
    e.add_argument("--languages", default="deu+eng")
    e.add_argument("--title")

    args = ap.parse_args(argv)

    if args.cmd == "capabilities":
        from platen.caps import capabilities

        print(json.dumps(capabilities()), flush=True)
        return 0

    if args.cmd in ("detect", "process"):  # export-pdf checks its own dependencies
        try:
            import cv2  # noqa: F401
            import numpy  # noqa: F401
        except Exception as ex:
            return _fail(f"OpenCV/numpy not available: {ex}", 2)

    if args.cmd == "detect":
        from platen import imgio
        from platen.detect import detect

        try:
            img = imgio.load(args.input)
            bg = imgio.load(args.background) if args.background else None
        except Exception as ex:
            return _fail(str(ex), 1)
        if args.dpi <= 0:
            return _fail("--dpi must be positive", 1)
        try:
            res = detect(img, args.dpi, background=bg)
        except Exception as ex:
            return _fail(f"detection failed: {ex}", 1)
        print(json.dumps(res), flush=True)
        return 0

    if args.cmd == "process":
        from platen.pipeline import process

        corners = _json_arg(args.corners, "--corners") if args.corners else None
        if corners is not None and not (
            isinstance(corners, list) and len(corners) == 4
            and all(isinstance(c, list) and len(c) == 2 and all(isinstance(v, (int, float)) for v in c) for c in corners)
        ):
            return _fail("--corners must be [[x,y],[x,y],[x,y],[x,y]] (fractions)", 1)
        try:
            res = process(
                args.input, args.output_dir, args.name, kind=args.kind, dpi=args.dpi,
                corners=corners, color=args.color, rotation=args.rotation,
            )
        except Exception as ex:
            return _fail(f"processing failed: {ex}", 1)
        print(json.dumps(res), flush=True)
        return 0

    if args.cmd == "export-pdf":
        from platen.export import MissingDependency, emit, export_pdf

        try:
            res = export_pdf(args.list, args.output, ocr=args.ocr, languages=args.languages, title=args.title)
        except MissingDependency as ex:
            return _fail(str(ex), 2)
        except Exception as ex:
            return _fail(f"export failed: {ex}", 1)
        emit(res)
        return 0

    return _fail(f"unknown command {args.cmd}", 1)


if __name__ == "__main__":
    sys.exit(main())
