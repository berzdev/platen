"""Tests for the platen worker. Synthetic scans only (tests/synth.py); small and fast."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time

import cv2
import numpy as np
import pytest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)
sys.path.insert(0, HERE)

import synth  # noqa: E402
from synth import Item, Layout  # noqa: E402

from platen import refine  # noqa: E402
from platen.detect import detect  # noqa: E402
from platen.pipeline import process  # noqa: E402

WORKER = os.path.join(ROOT, "platen_worker.py")


def run(*args, check=True):
    p = subprocess.run([sys.executable, "-I", WORKER, *args], capture_output=True, text=True)
    lines = [l for l in p.stdout.splitlines() if l.strip()]
    out = json.loads(lines[-1]) if lines else None
    if check:
        assert p.returncode == 0, p.stdout + p.stderr
    return p.returncode, out, lines


def match(regions, truth_items, tol_mm=3.0):
    """Every truth item has a detected region with all corners within tol_mm."""
    errs = []
    for it in truth_items:
        q = it.corners_frac()
        errs.append(min((synth.max_corner_error_mm(r["corners"], q) for r in regions), default=999.0))
    assert max(errs) <= tol_mm, errs
    return errs


# ---------------------------------------------------------------- detect


@pytest.mark.parametrize("seed", [1, 2, 3, 4])
def test_detect_random_photos(seed):
    layout = synth.random_photos(seed, n=3, margin=1.0)
    img = synth.render(layout, 75)
    t0 = time.perf_counter()
    res = detect(img, 75)
    assert time.perf_counter() - t0 < 0.5
    assert res["layout"] == "photos"
    assert len(res["regions"]) == len(layout.items)
    match(res["regions"], layout.items)
    for r in res["regions"]:
        assert r["kind"] == "photo"
        assert 0 <= r["confidence"] <= 1
        assert -45 < r["angle"] <= 45


def test_detect_white_border_photos():
    items = [
        Item("photo", (60, 90), (89, 127), -6, border=7, seed=1, white=248, radius=3),
        Item("photo", (160, 100), (89, 127), 9, border=5, seed=2, white=246, gloss=0.05),
        Item("photo", (100, 230), (127, 89), 3, border=8, seed=3, white=250),
    ]
    res = detect(synth.render(Layout(items), 75), 75)
    assert len(res["regions"]) == 3
    match(res["regions"], items)


def test_detect_photos_touching_side_by_side():
    items = [Item("photo", (57, 100), (102, 152), 0, seed=5), Item("photo", (159, 100), (102, 152), 0, border=5, seed=6)]
    res = detect(synth.render(Layout(items), 75), 75)
    assert len(res["regions"]) == 2
    match(res["regions"], items)


def test_detect_photos_touching_at_corner():
    items = [Item("photo", (62, 98), (89, 127), 10, seed=7), Item("photo", (152.5, 197), (89, 127), -14, border=6, seed=8)]
    res = detect(synth.render(Layout(items), 75), 75)
    assert len(res["regions"]) == 2
    match(res["regions"], items)


def test_detect_photo_at_bed_edge_is_found():
    items = [Item("photo", (43, 140), (89, 127), 0, seed=9)]  # 1.5 mm beyond the left edge
    res = detect(synth.render(Layout(items), 75), 75)
    assert len(res["regions"]) == 1
    c = np.asarray(res["regions"][0]["corners"])
    assert c[:, 0].min() == 0.0


def test_detect_empty_and_dust():
    img = synth.render(Layout([]), 75)
    # dust specks and a hair
    cv2.circle(img, (200, 300), 1, (120, 120, 120), -1)
    cv2.line(img, (400, 500), (430, 560), (150, 150, 150), 1)
    res = detect(img, 75)
    assert res == {"regions": [], "layout": "empty"}


def test_detect_small_item_low_confidence():
    items = [Item("photo", (100, 100), (15, 15), 0, seed=3)]
    res = detect(synth.render(Layout(items), 75), 75)
    assert len(res["regions"]) == 1
    assert res["regions"][0]["confidence"] <= 0.3


@pytest.mark.parametrize("white", [246.0, 234.0])  # paper brighter than the lid / as bright as the lid
def test_detect_document_in_corner(white):
    items = [Item("document", (216 - 74, 297 - 105), (148, 210), 0, seed=4, white=white)]
    res = detect(synth.render(Layout(items), 75), 75)
    assert res["layout"] == "document"
    docs = [r for r in res["regions"] if r["kind"] == "document"]
    assert len(docs) == 1
    match(docs, items, tol_mm=4.0)


def test_detect_a4_document_covering_the_bed():
    items = [Item("document", (216 - 105, 297 - 148.5), (210, 297), 0, seed=9, white=246)]
    res = detect(synth.render(Layout(items), 75), 75)
    assert res["layout"] == "document"
    match(res["regions"], items, tol_mm=4.0)


def test_detect_with_background():
    layout = synth.random_photos(11, n=2, margin=1.0)
    empty = synth.render(Layout([], seed=99), 75)
    res = detect(synth.render(layout, 75), 75, background=empty)
    assert len(res["regions"]) == 2
    match(res["regions"], layout.items)


def test_detect_higher_dpi_preview():
    layout = synth.random_photos(5, n=2, margin=1.0)
    res = detect(synth.render(layout, 150), 150)
    match(res["regions"], layout.items)


# ---------------------------------------------------------------- refine / cut


def test_cut_axis_aligned_is_lossless_crop():
    img = np.random.default_rng(0).integers(0, 255, (100, 120, 3), dtype=np.uint8)
    out = refine.cut(img, np.array([[10, 20], [60, 20], [60, 90], [10, 90]], float))
    assert out.shape == (70, 50, 3)
    assert np.array_equal(out, img[20:90, 10:60])


def test_corner_order_decides_quarter_turn():
    img = np.zeros((100, 200, 3), np.uint8)
    img[:, :100] = (0, 0, 255)  # left half red
    c = np.array([[0, 0], [200, 0], [200, 100], [0, 100]], float)
    a = refine.cut(img, c)
    b = refine.cut(img, np.roll(c, -1, axis=0))  # TR first: the item's top is the scan's right edge
    assert a.shape == (100, 200, 3) and b.shape == (200, 100, 3)
    assert b[0, 50, 2] == 0 and b[-1, 50, 2] == 255  # red (scan left) ends up at the bottom


def _photo_scan(dpi, **kw):
    it = Item("photo", (60, 80), (89, 127), kw.pop("angle", 8.0), seed=kw.pop("seed", 21), **kw)
    area = (5, 5, 120, 160)
    img = synth.render(Layout([it]), dpi, area_mm=area)
    truth = (it.corners_mm() - [area[0], area[1]]) / [area[2] - area[0], area[3] - area[1]]
    return img, truth, it


@pytest.mark.parametrize("border", [0.0, 6.0])
def test_process_photo_exact_edges(tmp_path, border):
    dpi = 150
    img, truth, it = _photo_scan(dpi, border=border, white=248)
    raw = tmp_path / "raw.png"
    cv2.imwrite(str(raw), img)
    # a 75 dpi detection is off by up to ~1 mm: perturb the corners outward
    rng = np.random.default_rng(1)
    c = truth + (truth - truth.mean(0)) * 0.01 + rng.uniform(-0.004, 0.004, truth.shape)
    res = process(str(raw), str(tmp_path), "p", kind="photo", dpi=dpi, corners=c.tolist(), color="original")
    assert res["image"].endswith(".jpg") and os.path.isfile(res["thumb"])
    ppm = dpi / 25.4
    assert abs(res["width"] - it.size[0] * ppm) <= 4
    assert abs(res["height"] - it.size[1] * ppm) <= 4
    out = cv2.imread(res["image"]).astype(np.float32)
    # no lid fringe: the outermost rows/columns are not lid-coloured (lid ~ (230, 233, 234))
    lid = np.array([230.0, 233.0, 234.0])
    for edge in (out[0], out[-1], out[:, 0], out[:, -1]):
        near_lid = (np.abs(edge - lid).max(axis=1) < 6).mean()
        assert near_lid < 0.2, near_lid
    from PIL import Image

    with Image.open(res["image"]) as im:
        assert tuple(round(v) for v in im.info["dpi"]) == (dpi, dpi)
        from PIL import JpegImagePlugin

        assert JpegImagePlugin.get_sampling(im) == 0  # 4:4:4


def test_process_photo_rotation_and_warnings(tmp_path):
    dpi = 100
    img, truth, it = _photo_scan(dpi, angle=0.0)
    raw = tmp_path / "raw.png"
    cv2.imwrite(str(raw), img)
    res = process(str(raw), str(tmp_path), "p", kind="photo", dpi=dpi, corners=truth.tolist(), rotation=90)
    assert res["width"] > res["height"]  # portrait print turned by the user
    assert res["warnings"] == []
    small = [[0.5, 0.5], [0.55, 0.5], [0.55, 0.55], [0.5, 0.55]]
    res = process(str(raw), str(tmp_path), "q", kind="photo", dpi=dpi, corners=small)
    assert "small" in res["warnings"]
    edge = [[0, 0], [0.5, 0], [0.5, 0.5], [0, 0.5]]
    res = process(str(raw), str(tmp_path), "r", kind="photo", dpi=dpi, corners=edge)
    assert "cut" in res["warnings"]


def test_process_document_finds_paper_and_bw(tmp_path):
    dpi = 100
    it = Item("document", (110, 150), (148, 210), 1.5, seed=4, white=246)
    img = synth.render(Layout([it]), dpi)
    raw = tmp_path / "raw.png"
    cv2.imwrite(str(raw), img)
    res = process(str(raw), str(tmp_path), "d", kind="document", dpi=dpi, color="bw")
    assert res["image"].endswith(".png")
    assert synth.max_corner_error_mm(res["corners"], it.corners_frac()) < 2.0
    from PIL import Image

    with Image.open(res["image"]) as im:
        assert im.mode == "1"
        assert tuple(round(v) for v in im.info["dpi"]) == (dpi, dpi)
    ppm = dpi / 25.4
    assert abs(res["width"] - 148 * ppm) < 6 and abs(res["height"] - 210 * ppm) < 6
    res = process(str(raw), str(tmp_path), "c", kind="document", dpi=dpi, color="color")
    page = cv2.imread(res["image"])
    assert np.median(page) >= 245  # paper normalised to white


def test_process_raw_keeps_everything(tmp_path):
    img = synth.render(synth.random_photos(2, n=2), 50)
    raw = tmp_path / "raw.png"
    cv2.imwrite(str(raw), img)
    res = process(str(raw), str(tmp_path), "r", kind="raw", dpi=50, color="gray")
    assert (res["width"], res["height"]) == (img.shape[1], img.shape[0])
    assert res["corners"] is None


# ---------------------------------------------------------------- CLI contract


def test_capabilities():
    _, out, _ = run("capabilities")
    assert out["available"] is True
    assert isinstance(out["ocr"], bool) and isinstance(out["ocr_languages"], list)
    assert out["version"]


def test_cli_detect_and_process(tmp_path):
    layout = synth.random_photos(7, n=2, margin=1.0)
    prev = tmp_path / "prev.png"
    cv2.imwrite(str(prev), synth.render(layout, 75))
    _, out, _ = run("detect", "--input", str(prev), "--dpi", "75")
    assert set(out) == {"regions", "layout"} and len(out["regions"]) == 2
    r = out["regions"][0]
    assert set(r) == {"kind", "corners", "angle", "confidence"}
    _, res, _ = run("process", "--input", str(prev), "--output-dir", str(tmp_path / "o"), "--name", "x",
                    "--kind", "photo", "--dpi", "75", "--corners", json.dumps(r["corners"]))
    assert set(res) == {"image", "thumb", "width", "height", "dpi", "corners", "warnings"}
    assert os.path.isfile(res["image"])


def test_usage_and_input_errors(tmp_path):
    code, out, _ = run("process", "--input", "x", check=False)
    assert code == 1 and "error" in out
    code, out, _ = run("nonsense", check=False)
    assert code == 1 and "error" in out
    bad = tmp_path / "bad.png"
    bad.write_bytes(b"not an image")
    code, out, _ = run("detect", "--input", str(bad), "--dpi", "75", check=False)
    assert code == 1 and "error" in out
    code, out, _ = run("process", "--input", str(bad), "--output-dir", str(tmp_path / "o"), "--name", "x",
                       "--kind", "photo", "--dpi", "300", check=False)
    assert code == 1 and "error" in out
    assert not os.path.exists(tmp_path / "o") or os.listdir(tmp_path / "o") == []
    code, out, _ = run("process", "--input", str(bad), "--output-dir", str(tmp_path), "--name", "x",
                       "--kind", "photo", "--dpi", "300", "--corners", "[1,2]", check=False)
    assert code == 1 and "corners" in out["error"]


def test_export_pdf_mixed_page_sizes(tmp_path):
    a = tmp_path / "a.jpg"
    b = tmp_path / "b.png"
    from platen import imgio

    imgio.save_jpeg(str(a), np.full((300, 200, 3), 128, np.uint8), 100)  # 2 x 3 in
    imgio.save_bilevel_png(str(b), np.ones((600, 300), bool), 300)  # 1 x 2 in
    lst = tmp_path / "pages.json"
    lst.write_text(json.dumps([str(a), str(b)]))
    out = tmp_path / "out.pdf"
    _, res, lines = run("export-pdf", "--list", str(lst), "--output", str(out), "--title", "T")
    assert res["done"] is True and out.is_file()
    assert any("progress" in json.loads(l) for l in lines[:-1])
    data = out.read_bytes()
    boxes = re.findall(rb"/MediaBox\s*\[\s*0 0 ([\d.]+) ([\d.]+)\s*\]", data)
    sizes = sorted((round(float(w)), round(float(h))) for w, h in boxes)
    assert sizes == [(72, 144), (144, 216)]


def test_export_ocr_missing_dependency(tmp_path):
    a = tmp_path / "a.jpg"
    cv2.imwrite(str(a), np.full((50, 50, 3), 200, np.uint8))
    lst = tmp_path / "pages.json"
    lst.write_text(json.dumps([str(a)]))
    env = dict(os.environ, PATH="/nonexistent")
    p = subprocess.run([sys.executable, "-I", WORKER, "export-pdf", "--list", str(lst), "--output", str(tmp_path / "o.pdf"), "--ocr"],
                       capture_output=True, text=True, env=env)
    assert p.returncode == 2
    assert "error" in json.loads(p.stdout.splitlines()[-1])
