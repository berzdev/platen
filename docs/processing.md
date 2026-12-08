# Image processing (worker)

`worker/platen_worker.py` finds photos and documents on flatbed scans, cuts them out, finishes
them (colour mode, orientation) and assembles PDFs. `platend` runs it as a short-lived
subprocess per job. The interface (arguments, JSON on stdout, logs on stderr) is defined in
[api.md → Worker contract](api.md#worker-contract-internal). The worker is derived from
folio's worker (same author, Apache-2.0): CLI conventions, image writing, the document colour
modes and the PDF export are shared; the camera-specific parts (book perspective, spreads,
fingers, flat-field) are not needed on a flatbed and were dropped.

```
worker/
├── platen_worker.py     CLI entry point (capabilities | detect | process | export-pdf)
├── platen/
│   ├── lid.py           model of the scanner lid (the background of every scan)
│   ├── detect.py        the `detect` command: items on a preview, splitting touching items
│   ├── refine.py        exact edges at full resolution, the high-quality cut
│   ├── pipeline.py      the `process` command
│   ├── enhance.py       colour / gray / bw (banded, no full-res float copies), photo levels
│   ├── orient.py        text orientation of documents (tesseract OSD)
│   ├── geometry.py      deskew, quarter turns
│   ├── export.py        the `export-pdf` command (img2pdf + ocrmypdf)
│   ├── caps.py          the `capabilities` command
│   └── imgio.py         JPEG 4:4:4 / 1-bit PNG writing with DPI, atomic
├── tests/               pytest; synthetic scans from tests/synth.py (no binary fixtures)
└── requirements.txt
```

## Installation

Distribution packages (recommended on a scanner box):

```bash
sudo apt-get install -y python3-opencv python3-numpy python3-pil python3-img2pdf \
                        tesseract-ocr ocrmypdf tesseract-ocr-deu tesseract-ocr-eng
python3 -I worker/platen_worker.py capabilities
```

or a virtualenv:

```bash
cd worker && python3 -m venv .venv && .venv/bin/pip install -r requirements.txt pytest
.venv/bin/python -m pytest -q tests        # ~5 s
```

`tesseract` (with its `osd` data, part of the `tesseract-ocr` package) is optional: without it,
documents keep the orientation in which they lay on the glass. `ocrmypdf` + language packages are
optional: without them, `export-pdf --ocr` fails with exit code 2. `capabilities` reports
`ocr`, `ocr_languages` (exactly `tesseract --list-langs` without `osd`) and `osd`.

Always run the worker with `python3 -I` (isolated mode). The script adds only its own directory
to `sys.path`.

## Exit codes and errors

| Code | Meaning |
|---|---|
| 0 | success; result JSON on stdout (last line) |
| 1 | bad input (also invalid arguments, unreadable image) or processing failed; stdout gets `{"error": "..."}` |
| 2 | missing dependency (OpenCV/numpy for `detect`/`process`; img2pdf, or ocrmypdf/tesseract with `--ocr`, for `export-pdf`) |

Steps that cannot do their job (refinement, deskew, orientation, tone) fall back and log; they
never fail an item. Files written by a failed `process` call are removed.

## Coordinates

Corners are fractions of the input image, `x = px / width` where pixel *i* spans `[i, i+1)`
(pixel-edge convention), clockwise from the item's top-left. Detected rectangles get the corner
order that makes the item's rotation lie in (−45°, 45°]; `angle` is that rotation, **positive =
counter-clockwise** as seen in the scan image. The daemon re-orders the corners for the user's
view (`orientation` 180) before `process`; the worker cuts in the order it receives, so the
corner order alone decides the 90° steps of a photo. Items sticking out of the bed have their
corners clamped to 0…1.

## The lid model (`lid.py`)

Everything that is not lid is an item. On a Canon LiDE 400 the closed lid scans as neutral gray
≈ 233 (Lab L ≈ 236) with a noise σ ≈ 0.7 at 75 dpi, a few faint CIS column stripes, the
outermost 3–6 columns up to 30 levels darker (sensor ends) and the last row/column darker still.
Real items lift the lid slightly: around the sticky notes in the test scans the lid is ~1 level
brighter for a few mm.

* The lid level is the most frequent near-white level (L ≥ 215, low chroma). When a document
  covers most of the bed, paper may be the most frequent white: among the clear histogram peaks,
  the lid is the one **without text nearby** (text = a high density of small dark structures,
  black-hat filter; a single shadow line is not text).
* Deviations are modelled as separable column + row profiles (medians over lid-like pixels), so
  the darker sensor ends and stripes do not become items. In the outermost 3 rows/columns, darker
  pixels are accepted as lid (but never brighter ones: paper at the bed edge must stay paper).
* σ is measured (MAD) on the lid pixels.
* `--background empty.png` (a preview of the empty bed with the lid closed) replaces the model by
  that image per pixel; a global level offset (lamp drift) is removed, edges that are already in
  the background are ignored. Anything lying on the glass in both previews (the sticky notes of
  the test scans) is then not an item, and white photo borders that look exactly like the lid
  are separated by their edge only. Without a background, the model works from the scan alone.

## `detect` (preview → regions)

Input ≈ 640 × 880 px at 75 dpi (the daemon scans previews at 150 dpi and downscales them;
higher-dpi inputs are reduced to ≈ 100 dpi by the worker itself). On the real LiDE 400 previews
of the empty bed the three sticky notes come out as three `photo` regions with confidence 0.3
and their real tilt (−1.8°, 2.2°, −0.6°).

1. **Lab image**, blurred lightly (σ 0.8 px); **distance from the lid** per pixel:
   √(ΔL² + 4·(Δa² + Δb²)) (chroma counts double: photo paper is often bluish, the lid neutral).
2. **Foreground** = hysteresis threshold of the distance (strong `max(7, 8σ)`, weak
   `max(4, 4.5σ)`), **plus long edges** (Canny on L with thresholds from σ, only edge chains
   ≥ 6 mm): white paper on the white lid often differs only by its edge / shadow line.
3. Closing (≈ 1 px), **hole filling**: holes are filled (text gaps, lid-coloured photo content),
   except a large hole that looks like lid — that is lid enclosed by items touching each other or
   the bed edge — unless it is a clean rectangle (then it is white paper of which only the
   outline was found). Opening (≈ 1.6 mm) removes hairs, scratches and edge fringes; components
   below 6 × 6 mm are dust.
4. **Rectangle fit** per component: start from `minAreaRect`, then fit each side to the outline
   points of its central 76 % (rounded corners and neighbours are ignored there): Huber line fits
   give a common angle (weighted median of the side deviations), side positions are medians.
5. **Splitting touching items** (component not a good rectangle, fill < 0.95, or bigger than any
   photo, i.e. > 13 × 20 cm):
   * at a **neck** (items touching at a corner or along a short stretch): erode step by step
     (1.5, 2.5, 3.5, 5, … px) until the blob falls apart into ≥ 2 cores, grow each core back by
     the erosion radius (opening by reconstruction — exact for rectangles, unlike a watershed);
   * along a **straight edge** (items touching along a side): Hough segments inside the blob,
     collinear ones grouped; a cut is only valid if the edge covers ≥ 85 % of the contact line,
     the parts are ≥ 15 mm wide and each part is a good rectangle (fill ≥ 0.95 when the blob was
     one already). Equally good cuts are ranked by the **dark valley** along the line: the border
     between two prints is a thin dark line (paper edges), an edge in the picture or between a
     white border and the picture is a step;
   * a split is kept only if it explains the blob clearly better (mean fill + 0.03); recursive.
   Documents (large and paper-like) are never cut along lines (text lines are straight edges too).
6. **Documents as bright as the lid** (only text is foreground): dense text blocks that are not
   inside a found document become a document, grown on each side to the nearest straight edge
   parallel to it (the paper edge, ≤ 50 mm away), else to the bed edge if near, else by 10 mm;
   regions inside it (text lines detected as items) are dropped. Confidence ≤ 0.6.
7. **Classification**: inside the rectangle (12 % inset, so white borders do not count) the share
   of plain paper (within 8 levels of the brightest tenth, neutral). Document if > 50 % and the
   item is ≥ 45 mm wide; else photo. Sticky notes are photos (coloured).
8. **Confidence** = 0.45 … 1.0 from the rectangularity (fill 0.8 … 0.97); × 0.85 for split items,
   × 0.8 for items touching the bed edge (may be incomplete, or the visible part of something
   lying outside, like the notes), ≤ 0.3 for small items (< 20 mm) and for thin strips at the
   bed edge (< 25 mm visible: the sticky notes of the test scans), ≤ 0.6 for text-block
   documents. Outline points on the scan border are not used for the rectangle fit, so an item
   sticking out keeps its own angle.
9. **Layout**: `empty` (no regions), `photos` (only photos), `document` (one document), `mixed`
   otherwise. Small items and thin strips at the bed edge (< 25 mm) do not decide the layout
   (a sticky note next to a document still gives `document`). Regions are sorted in rows
   top-to-bottom, then left-to-right (scanner coordinates).

## `process` (raw scan → item)

The raw PNG is loaded once (BGR, 8 bit). All analysis runs on a 75 dpi copy; full resolution is
touched only by the edge strips, the one warp, the tone curves (lookup tables / banded) and the
save. No full-resolution float copy is made.

1. **Region**: `--corners` (fractions); for `document` without corners the paper is found with
   the detection above on the 75 dpi copy (largest document, else the largest item ≥ 5 % of the
   scan); nothing found → the whole scan. `raw` always uses the whole scan.
2. **Refinement at full resolution** (`refine.py`), per side:
   * a strip ±3 mm across the side (central 84 % of its length) is resampled from the full image
     (`remap`, only the strip), converted to Lab;
   * lid reference = the strip's outermost 0.5 mm; if that is not lid-coloured (the region was
     drawn inside a photo, a neighbour touches, the scan ends) the side is left as given;
   * per column, from outside: the first pixels that differ from the lid (2 in a row, or 1
     clearly — a thin shadow line); then the **sub-pixel edge** is where a pixel becomes closer to
     the lid colour than to the item's own colour 0.8 mm inside. This puts a thin shadow line
     (darker than the lid) outside the item, both next to white borders and next to dark content.
     Where the item's edge is lid-coloured itself (white border, glossy print darkened at the
     edge), the inner side of the shadow line is taken;
   * robust line fit over the columns (iterative, residual < max(1.5 px, 2.5 × median)), ≥ 25 %
     of the columns must agree; adjacent sides intersect in the corners (a corner moves at most
     2 × 3 mm);
   * **inset**: every refined side moves inward by `clamp(0.06 mm, 1, 3) px` (1 px at 300 dpi,
     1.4 px at 600, 2.8 px at 1200) so no anti-aliased lid fringe remains. Sides with lid outside
     but no clear edge move inward by 0.3 mm (the uncertainty of a 75 dpi detection).
3. **Cut** (`refine.cut`): an axis-aligned rectangle is cropped without resampling; a rotated
   rectangle is one `warpAffine`, anything else one `warpPerspective`, both **Lanczos-4**, at the
   native resolution (output size = mean side lengths). The first corner becomes the top-left.
4. **Warnings**: `small` (shorter side < 20 mm), `cut` (a corner within 0.6 mm of the scan
   border — the daemon scans with a 3 mm margin, so this means the item touches the bed edge).
5. **Documents** only: deskew by the text (projection profiles, ±3°, applied from 0.25°; not in
   `original`), then **text orientation** with tesseract OSD (`--psm 0`, at ≤ 300 dpi): only
   90/180/270° turns with orientation confidence ≥ 5 (a dense page gives 10–15, sparse pages
   0–3); then lid-coloured areas connected to the page border (dog-ears, rounded corners) are
   painted white (only if paper and lid differ, not in `original`).
6. **Tone** (`--color`):

   | kind | color | gray | bw | original |
   |---|---|---|---|---|
   | photo | mild auto-levels: one linear curve for all channels (no hue shift), only for prints that do not use the range, gain ≤ 1.12 | luminance | adaptive binarisation | untouched |
   | document | illumination normalised (paper → 245), white balance on the paper, levels, light unsharp mask | same without colour | Sauvola (≈ 4 mm window), dark areas < 110 stay black (logos are not hollowed out), specks removed | untouched |
   | raw | as scanned | luminance | adaptive binarisation | untouched |

7. **User rotation** (`--rotation`, after the automatic one), **save**: JPEG with DPI, 4:4:4
   chroma, q95 for photos and raw, q92 for documents; `bw` → 1-bit PNG (ideal for OCR and
   CCITT-like compression); thumbnail ≤ 400 px wide. (The daemon adds its own `cut` warning for
   items within 1 mm of the bed edge and de-duplicates.) Writes are atomic (`.tmp` + rename).

## `export-pdf`

As in folio: img2pdf embeds the JPEG/PNG files **without re-encoding**, each page sized from
its image's DPI (photos and document pages of different sizes mix correctly). With `--ocr`,
`ocrmypdf --output-type pdfa --optimize 1 --skip-text --language … --jobs ≤ 4` makes it
searchable; `TMPDIR` is a fresh `platen-ocr-*` directory in `/var/tmp` (override:
`PLATEN_OCR_TMP`; Ubuntu's AppArmor profile for Ghostscript only allows `/tmp` and `/var/tmp`,
and `/tmp` is often a small tmpfs), stderr goes to a file, everything is removed on success and
failure, stale directories older than a day are removed first. Unlike folio, **no
`--rotate-pages`**: documents were turned upright by `process` already, and photos must never be
turned by a text heuristic. Progress lines `{"progress": x}`, last line
`{"done": true, "output": "…"}`. The page list is a JSON array of image paths.

## Measured timings

Whole CLI call (Python start-up and imports ≈ 0.12 s included), AMD Ryzen 7 3800X VM, pip
OpenCV 5.1, synthetic scans on the real LiDE 400 lid scan:

| Call | Time | Peak RSS |
|---|---|---|
| `detect`, 75 dpi preview (638 × 877), 3 photos + 3 notes | 0.20–0.23 s (0.06–0.25 s in-process, touching items cost most) | 96 MB |
| `detect --background` | 0.20 s | 107 MB |
| `process` photo 90 × 130 mm, 300 dpi | 0.27 s | 93 MB |
| `process` photo, 600 dpi | 0.51 s | 182 MB |
| `process` photo, 1200 dpi (4700 × 6600 px input) | 1.37 s | 463 MB |
| `process` document, whole bed A4, 300 dpi, color / bw | 0.70 / 0.60 s | 157 / 129 MB |
| `process` document, whole bed A4, 600 dpi, color / bw | 1.66 / 1.40 s | 355 / 283 MB |

tesseract OSD adds ≈ 0.7 s per document page (measured on the test box). PNG decoding of the
raw scan is a large share at 600/1200 dpi.

## Accuracy on simulated scans

Scenes composited onto the real empty-bed scan (lid texture, stripes, the three sticky notes),
75 dpi detection: corner error of fully visible photos 0.8–1.0 mm (the 75 dpi mask includes the
1-px shadow; refinement removes it), 2–3 mm for photos with white borders whose edge is
darkened (gloss), up to 4 mm for items sticking out of the bed (clamped corners). After the
full-resolution refinement the outermost output rows/columns contain no lid on all simulated
photos (white borders, dark content, touching neighbours), except at rounded corners.

## Limits / open issues

* **Calibrated on simulations.** The lid model is measured on real LiDE 400 previews, but items
  are synthetic: real shadow strength at paper edges, the brightness of real photo paper and
  copy paper vs. the lid, curled prints and glossy reflections need real scans to tune
  thresholds (real scans are welcome, see CONTRIBUTING.md).
* **Rounded photo corners** keep the lid colour in the four corner triangles (the cut is a
  rectangle); the colour is near-white.
* **Photos touching along a side with identical content at the contact** (e.g. two scans of the
  same print side by side) can only be split if an edge is visible along ≥ 85 % of the contact.
  Photos that overlap (one lying on the other) are cut along the visible edge, the hidden part is
  lost.
* A single photo larger than 13 × 20 cm with a perfectly straight horizon across its full width
  may be split along it if that line is darker than both sides.
* **Paper as bright as the lid** is found through its text and the straight paper edges; a
  nearly empty page in that case falls back to the bed edges or a 10 mm margin around the text.
  `--background` helps.
* Items sticking out of the bed have clamped corners, i.e. not exactly rectangular regions.
* OSD needs enough text; sparse pages keep the scanner orientation (by design: confidence ≥ 5).
* `bw` for photos is a text binarisation (no dithering).

## Tests

`tests/test_worker.py` (27 tests, ≈ 5 s) renders synthetic beds with `tests/synth.py` (lid
with sensor fall-off and noise, photos with white borders, rounded corners, gloss fall-off, thin
one-sided edge shadows, documents with text lines) and checks: detection of random layouts,
white borders, items touching along a side and at a corner, items at the bed edge, dust,
small items, documents in a corner (brighter than and as bright as the lid), an A4 page
covering the bed, `--background`, lossless axis-aligned crop, corner order → quarter turns, exact
photo edges at 150 dpi without lid fringe, JPEG DPI and 4:4:4, document crop + bw 1-bit PNG,
raw, CLI contract and error paths, PDF page sizes from DPI, OCR missing → exit 2.
