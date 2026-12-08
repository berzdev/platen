<div align="center">

# platen

**Scan photos and documents on Linux with a flatbed scanner and your browser.**

Preview · automatic photo detection · several photos in one pass · straight, cropped results ·
searchable PDF/A · hardware buttons

[![CI](https://github.com/berzdev/platen/actions/workflows/ci.yml/badge.svg)](https://github.com/berzdev/platen/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

<img src="docs/images/screenshot-dark.png" alt="platen web UI" width="860">

</div>

---

platen turns a USB flatbed scanner into a scanning station for the whole household. Plug the
scanner into any Linux box (a desktop, a mini PC, a home server) and scan from any device on your
network. Put four photos on the glass, press one button, and get four separate photos back:
cropped, straightened and upright. A letter becomes a clean, deskewed page, ready for a
searchable PDF.

It uses the scanner drivers you already have (SANE). There is no vendor software, no account and
no cloud.

## Highlights

- **Several photos in one pass.**
  - A quick preview finds every photo on the glass, even when they touch each other.
  - platen then scans **only the bounding box** of the photos at high resolution, not the whole
    bed: 600 dpi for four 10 × 15 cm prints takes a fraction of an A4 scan.
  - Each photo is cut out with a sub-pixel edge fit at full resolution, so no lid shows at the
    border, and comes out upright the way it lies on the glass.
- **Clean documents.** Crop to the paper, deskew by the text, automatic text orientation
  (Tesseract), even lighting. Color modes: color, gray, B&W (1-bit) and untouched original.
- **You stay in control.** Move, rotate, add or delete regions on the preview before you scan.
  Fix a crop, the rotation or the color mode of any result later. Raw scans are stored
  losslessly and never modified, so every item can be reprocessed.
- **Live progress.** The scan grows on screen while the scanner moves, and can be cancelled.
- **Hardware buttons.** Map the scanner's buttons to *scan document*, *scan photos*, *preview*
  or *raw scan*, and scan without touching a computer.
- **Searchable PDF/A** with OCR (OCRmyPDF + Tesseract, any language), or a **ZIP** with the
  images and the lossless raw scans.
- **Works in any browser**: desktop, tablet or phone, dark and light, English and German.
  Several browsers can be connected at once and stay in sync live.
- **Robust and light.**
  - One small Rust binary with the web UI built in.
  - Image processing runs in separate short-lived processes, so a bad image never takes the
    scanner down.
  - Every scan is on disk (lossless PNG) before anything else happens. Unplugging the scanner,
    a restart or a crash loses nothing.

### Compared with scanservjs

[scanservjs](https://github.com/sbs20/scanservjs) is the established SANE web front end and a
good choice if you want a remote control for `scanimage`: it exposes every scanner option and
supports many scanners, ADF and batch modes. It hands you the scanned image as it is. platen is
narrower and does the image processing: it finds, separates, crops, straightens and turns photos
and documents, so a pass with four photos gives four finished files. If you mostly scan single
pages through an ADF, scanservjs is likely the better fit.

## Supported scanners

Any scanner that [SANE](http://www.sane-project.org/sane-mfgs.html) supports should work: platen
reads the resolutions, color modes, bed size and buttons from the driver.

| Scanner | Status |
|---|---|
| **Canon CanoScan LiDE 400** (SANE backend `pixma`) | ✅ tested: all resolutions, live progress, all 5 buttons |
| Other SANE flatbeds (USB backends such as `pixma`, `genesys`, `epson2`, `plustek`, …) | should work; buttons depend on the backend |
| Network scanners (`escl`, `airscan`) | work, but platen prefers a local USB backend when a scanner shows up both ways |

Reports for other models are very welcome: open an issue with `scanimage -L`, the model and
what worked.

## Quick start

On Debian, Ubuntu, Fedora or Arch, with the latest release:

```sh
curl -fsSL https://raw.githubusercontent.com/berzdev/platen/main/packaging/get.sh | sh
```

or from a release tarball or a source checkout:

```sh
sudo ./packaging/install.sh
```

This installs SANE, Python with OpenCV (in a venv), OCRmyPDF and Tesseract (German/English) and
the `platend` service. Then open **http://&lt;machine&gt;:8480**.

> platen has no login: run it on a network you trust (details in [docs/install.md → Security](docs/install.md#security)).

Check that the scanner is visible first: `scanimage -L` should list it.

## Using platen

### Photos

1. Put the photos on the glass (a few millimetres apart is best, touching works too) and close
   the lid.
2. **Preview** (`P`). platen scans the whole bed quickly and outlines every photo it finds.
3. Check the outlines: drag a region or its corners, rotate it (`Q`/`E`), draw a missing one,
   delete a false one (`Del`).
4. **Scan** (`Space`). platen scans only the bounding box around the photos at the chosen dpi
   (default 600) and cuts each photo out. Results appear one by one.

### Documents

Choose the *Document* preset (`2`), put the page on the glass and scan. platen finds the paper,
crops, deskews and turns it upright. Pick *gray* or *B&W* for smaller, OCR-friendly pages. Collect
several pages in one project and **Export** a searchable PDF.

### Raw scans

The *Raw* preset (`3`) scans the area untouched (only the color mode is applied), for anything
platen should not interpret: artwork, odd shapes, film holders.

Keyboard: `Space` scans, `P` previews, `1`–`3` choose the preset, `Esc` cancels, `R` rotates in
the viewer, `?` shows all shortcuts.

### Hardware buttons

platen polls the scanner's buttons while it is idle. In **Settings → Buttons** choose what each
button does (`document`, `photos`, `preview`, `raw` or nothing). *Which button is which?* listens
without scanning and shows the number of each button you press. Button scans go into the active project.

The LiDE 400 has five buttons. SANE's `pixma` backend folds them into two values (`button-1`,
`button-2`), but its `target` option tells them apart, so platen sees all five:

| Button (left to right) | Number | Default |
|---|---|---|
| PDF | 1 | scan a document |
| AUTO SCAN | 2 | scan photos (preview, then the photos found) |
| COPY | 3 | – |
| SEND | 4 | – |
| FINISH | 5 | – |

Other backends: the button number is the *N* of the backend's `button-N` option.

## How it works

```
 scanner ──USB/SANE──▶ platend (Rust) ──HTTP/SSE──▶ browser (Svelte)
                        │  ├ scanner thread: libsane (loaded at run time), scans, buttons, hotplug
                        │  ├ store: projects as JSON + lossless raw scans on disk (atomic writes)
                        │  └ jobs ──spawn──▶ worker (Python/OpenCV): detect, cut, enhance, PDF/OCR
```

Details: [architecture](docs/architecture.md) · [HTTP API](docs/api.md) ·
[image processing](docs/processing.md) · [web UI](docs/web.md) · [installation](docs/install.md)

Everything the UI does is available through the [HTTP API](docs/api.md), for scripts and home
automation.

## Development

```sh
make mock    # whole app with a simulated LiDE 400, no hardware needed → http://localhost:8480
             # (hot reload: npm --prefix web run mock & npm --prefix web run dev → :5173)
make dev     # daemon against a real scanner, data in ./data
make test    # Rust + worker + web checks
make release # tarball in dist/
```

Requirements: Rust (stable), Node 22+, Python 3.10+ with OpenCV. Building needs no SANE headers:
libsane is loaded at run time. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Copyright 2026 Paul Berz. Licensed under [Apache-2.0](LICENSE).

Release tarballs include `THIRD_PARTY_LICENSES.md` with the licenses of the Rust crates and npm
packages compiled into the binary (all permissive: MIT, Apache-2.0, BSD and similar), generated
by `tools/third_party_licenses.py`. The running daemon also serves the web UI's notices at
`/third-party-licenses.txt`. SANE, OpenCV, Tesseract, OCRmyPDF and Ghostscript are not shipped;
platen uses the versions installed on the system (libsane is loaded at run time, the others run
as separate processes).

platen is an independent project and not affiliated with or endorsed by Canon or the SANE
project. Product names are trademarks of their owners and are used only to identify compatible
hardware.
