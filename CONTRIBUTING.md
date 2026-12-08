# Contributing

Thanks for helping! Bug reports, reports about other scanner models and pull requests are all
welcome.

## Layout

```
crates/platend/  Rust daemon (SANE, storage, jobs, HTTP API)      → docs/architecture.md
worker/          Python image processing (OpenCV, PDF, OCR)       → docs/processing.md
web/             Svelte 5 web UI (+ mock daemon in web/mock/)       → docs/web.md
docs/            API contract, architecture, processing, install
packaging/       installer, systemd unit, udev rule
tools/           release helpers (third-party license notices)
```

`docs/api.md` is the contract between all three parts. Change it first, then the code.

## Working on…

- **The web UI**: no hardware needed. `npm --prefix web ci`, then `npm --prefix web run mock` and
  `npm --prefix web run dev` (hot reload on :5173). The mock simulates a LiDE 400 with photos on
  the glass; `curl -X POST localhost:8480/mock/button/1` presses a button, `/mock/unplug` and
  `/mock/plug` simulate hotplug.
- **Image processing**: `cd worker && python3 -m venv .venv && .venv/bin/pip install -r requirements.txt pytest`,
  then `.venv/bin/python -m pytest -q`. Run a single scan with
  `python3 -I worker/platen_worker.py detect --input preview.png --dpi 75` or
  `python3 -I worker/platen_worker.py process --input scan.png --output-dir out --name p1 --kind photo --dpi 600`.
  Tests use generated images only (`worker/tests/synth.py`), so please don't commit scans.
- **The daemon**: `make dev` with a scanner attached. `RUST_LOG=platend=debug` lists the SANE
  options of the device and shows button polling and worker details. Building needs no SANE
  headers (libsane is loaded at run time); running needs `libsane1` / `sane-backends`.
- **A new scanner**: if it works with `scanimage`, it most likely works with platen. Please open
  an issue with the output of `scanimage -L` and `scanimage -A` and what did or didn't work,
  especially the buttons (`RUST_LOG=platend=debug`, then press each button).

Real scans that platen gets wrong (photos not found, wrong edges, documents cut badly) help most.
If you attach one, use a picture without personal content, or describe the scene instead.

## Before you open a PR

```sh
make check  # everything CI checks: fmt, clippy, cargo test, pytest, svelte-check
```

Keep it simple: platen aims to do one thing well. Before you add a large feature, please open an
issue to discuss it first.

New dependencies must have a license compatible with Apache-2.0 (MIT, Apache-2.0, BSD, ISC,
Zlib, …). Copyleft code (GPL, AGPL, LGPL) must not be compiled into `platend` or the web bundle;
platend loads the system's libsane at run time and the worker may call such programs as separate
processes, like it calls Ghostscript. `tools/third_party_licenses.py` lists what the binary
contains.

By contributing you agree that your contribution is licensed under Apache-2.0 (section 5 of the
license).

## Privacy

Scans and logs can contain personal data: photos, letters, device serial numbers (SANE device
names such as `pixma:04A91912_…` include one), host names. Strip them before attaching anything to
an issue.
