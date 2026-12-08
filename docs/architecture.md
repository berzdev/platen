# Architecture

platen has three parts, each with one job. They talk through narrow, documented interfaces.

| Part | Language | Job | Interface |
|---|---|---|---|
| `platend` (`crates/platend`) | Rust | scanner (SANE), storage, jobs, HTTP | [HTTP API + SSE](api.md) |
| worker (`worker/`) | Python + OpenCV | detection, cropping, enhancement, PDF/OCR | [CLI + JSON](api.md#worker-contract-internal) |
| web UI (`web/`) | Svelte + TypeScript | everything the user sees | the HTTP API; embedded into the binary |

```
             ┌──────────────────────────── platend ─────────────────────────────┐
 scanner ◀──▶│ scanner thread ──progress/live JPEG──▶ app core ──▶ /api/events  │──▶ browsers
 (USB,       │ (libsane via dlopen;  ──button presses──▶   │   ──▶ /api/live.jpg  │
  SANE)      │  owns the device)    ◀──Scan / cancel────   │                      │
             │                              store (JSON + PNG/JPEG)  axum API    │
             │                                    │                             │
             │                              job runner ──spawn──▶ python worker │
             └──────────────────────────────────────────────────────────────────┘
```

## Why this split

- **Rust for the long-running part.** It owns the scanner and must never die, leak or stall. It is
  one binary (~5 MB) with the web UI compiled in. Idle it uses ~0.1 % CPU (button polling) and
  ~50 MB RAM. While scanning, memory holds one raw image: 600 dpi A4 RGB is ~107 MB.
- **Python for image processing.** OpenCV, NumPy, img2pdf and OCRmyPDF are the best tools for the
  job. Each job is a fresh process with a timeout. A crash or a hang affects one item and never
  the daemon or the scanner. Processing improves without recompiling.
- **A web UI, not a desktop app.** The scanner box can be headless, and you can scan from any
  device on the LAN. Several clients stay in sync through server-sent events.

## platend modules

| Module | Responsibility |
|---|---|
| `sane/ffi.rs` | `sane.h` mirrored exactly (types, enums, structs, constraint union) and libsane loaded at run time with `libloading` |
| `sane/mod.rs` | safe wrapper: init/exit, device list, open/close, option descriptors copied into Rust memory, get/set options (Fixed 16.16 conversion), start/read/cancel; device choice (local before network, never cameras) |
| `scanner.rs` | the **scanner thread**: owns SANE, runs scans (options → `sane_start` → read loop → `sane_cancel`), live view, cancel flag, button polling, hotplug retry |
| `image.rs` | line conversion (1/8/16 bit, padding), PNG writer (fast deflate, pHYs dpi, fsync + rename), JPEG, the incremental box-filtered live view |
| `geometry.rs` | bed fractions ↔ mm ↔ shot fractions, bounding box + margin, corner order for the user's orientation, reading order |
| `store.rs` | projects and items on disk, atomic JSON writes, safe ids |
| `worker.rs` | subprocess runner (`detect`, `process`, `export-pdf`) with a concurrency limit (`--jobs`) and timeouts |
| `app.rs` | settings, preview/scan jobs, item processing (per-item serialisation), button actions, exports, events |
| `api.rs` | axum routes, SSE, stored files, embedded web UI with SPA fallback |
| `guard.rs` | Host/Origin checks against DNS rebinding and CSRF |

### Why libsane is loaded at run time

SANE is a plain C library with a small, stable ABI that has not changed since SANE 1.0. platend
opens `libsane.so.1` (fallback `libsane.so`) with `dlopen` and resolves the 13 functions it needs:

- **Building needs nothing.** No `libsane-dev`, no bindgen, no pkg-config, no C toolchain in CI.
  Cross builds and static-ish release binaries stay simple.
- **The binary always starts.** Without SANE, platend serves the UI and reports
  `scanner.message: "SANE is not installed …"`. It retries every 30 s, so installing
  `libsane1` later needs no restart.
- **One source of truth.** `ffi.rs` reproduces `sane.h` by hand. Unit tests pin the struct
  layout (56-byte option descriptor on 64-bit, 24-byte `SANE_Parameters`) and the 16.16
  Fixed conversion.

### The scanner thread

SANE is not thread-safe, so one thread owns `Sane` and the open `Device`. The types are `!Send`,
so the compiler enforces this. Everything else talks to it:

- `Cmd::Scan{dpi, area, gray, progress}` over a channel, with a oneshot reply carrying the whole
  image.
- Cancel through an `AtomicBool`, checked before every `sane_read`. Then `sane_cancel` runs.
  On the LiDE 400 the job ends about 0.8 s after the request.
- `watch<ScannerInfo>` (connected, busy, model, resolutions, modes, bed, buttons) and
  `broadcast<ScannerEvent::Button(n)>` going the other way.

Idle work, between commands (`recv_timeout`):

- **Hotplug.** While disconnected it calls `sane_exit` + `sane_init` + `sane_get_devices` and opens
  the preferred device, then waits 5 s and tries again. With the escl/airscan backends installed,
  one round takes 7–10 s, so it repeats about every 12 s. It never spins.
- **Device choice.** `--device` pins a name. Otherwise the first local backend wins over
  `escl:`/`airscan:`/`net:`. `v4l:`/`gphoto2:` are never picked, because they could be another
  program's camera. On the test box the LiDE 400 shows up three times (`pixma:…`, `escl:…`,
  `airscan:…`): platend uses `pixma`. Only one device is ever open.
- **Stale handles.** A scan that fails with a SANE error closes the device and reconnects. If the
  failure came before any image data (option setting, `sane_start`), the scan is retried once.
  This recovers from an unplug/replug while idle, which pixma's button polling does not notice.

### Scan path

1. `POST …/scan` validates and plans in `app.rs`: preset defaults, the area (bed fractions), and
   for photos the regions. A job is claimed atomically; a second request gets **409**.
2. In the scanner thread the options are set in a fixed order:
   - `mode` first, because some backends reset other options when it changes.
   - `resolution`: the nearest supported value.
   - The area: `tl-x/tl-y` to the origin, then `br-x`, `br-y`, `tl-x`, `tl-y`, in mm as
     SANE_Fixed. The bed comes from the `br-x`/`br-y` constraint ranges.

   The values the backend actually took are read back. Then `sane_get_parameters` gives a size
   estimate, and a scan over 1 GiB is refused.
3. `sane_start` + `sane_read` (256 KiB reads) fill a line buffer:
   - `bytes_per_line` may include padding.
   - Depths 1, 8 and 16 bit are supported (16 → 8 bit, host byte order).
   - GRAY/RGB frames, and RED/GREEN/BLUE three-pass frames, are interleaved into RGB.
   - When the line count is unknown (`lines = -1`), progress is estimated from the area.

   Every 250 ms the progress callback updates the job; every 500 ms it also gets a new live JPEG.
   The live view is box-filtered by an integer factor to ≤ 1200 px wide and built incrementally,
   so each source row is touched once.
4. The image goes to `raw/<shot>.png` (lossless, fast deflate, dpi in pHYs, fsync + rename)
   **before** any item exists. 300 dpi A4: 10 MB, 130 ms.
5. Items are created as `processing`, `item` events go out, and the worker runs per item in the
   background (`--jobs` in parallel; runs of one item never overlap; a superseded run is skipped).

**Preview.** The whole bed at 75 dpi. The LiDE 400 is *slower* at 75 dpi (16.5 s) than at
150 dpi (9.5 s): its CIS sensor works at ≥ 300 dpi and the motor crawls for 75. So platend
scans at 150 dpi and box-downscales by 2. The result is saved to `data/preview.png`, `.jpg` and
`.json`, then `worker detect` runs, then the `preview` event goes out. The latest preview is
kept in memory and on disk, and is re-sent to every new SSE client.

**Photos.** The scan area is the bounding box of the regions plus 3 mm, clamped to the bed.
Each region becomes one item:

- Its corners are converted to fractions of the shot. The conversion uses the scanned origin
  read back from the device and the pixel size divided by the dpi.
- Corners are re-ordered clockwise starting at the corner that is top-left **for the user**. With
  `orientation: 180` that is the scanner's bottom-right. The worker cuts in that order, so photos
  come out upright as they lie on the glass.
- Items are numbered in the user's reading order.
- A region within 1 mm of the bed edge gets the warning `cut`.

### Hardware buttons

The scanner thread polls buttons while idle, about every 0.6 s: a `button-update` press blocks
≤ 300 ms in pixma, then the thread waits 300 ms. It reads `button-N`, and `target`/`original`
where present. A 0 → non-zero change is a press. Every press becomes a `button` SSE event, also
when its action is `none` (the UI's learn mode uses this). Then `settings.buttons["<n>"]`
decides:

- `preview`: runs a preview.
- `document` / `raw`: scans the whole bed into the active project (one is created if there is
  none). A small copy of the scan goes through `worker detect`. If the glass is empty, the scan
  is discarded with an `error` event instead of creating junk items.
- `photos`: runs a preview first (what lies on the glass is unknown), then scans the photos found.
  If there are none it sends an `error` event and scans nothing.
- While busy, a press is ignored with an `error` event. Presses during a scan are not polled at
  all.

**What pixma reports on the LiDE 400** (sane-backends 1.4, `pixma_mp150.c`; options listed in the
log at startup with `RUST_LOG=platend=debug`):

- `button-update` is an advanced Button option. Pressing it waits up to 300 ms for an interrupt
  event. Reading `button-1` with no update pending triggers the same poll.
- `button-1`, `button-2`, `original`, `target`, `scan-resolution`, `document-type`, `adf-status`
  and `adf-orientation` are read-only ints.
- The interrupt's byte 0x13 is the physical button. It ends up in `target`: 01 COPY,
  02 AUTO SCAN, 03 SEND, 05 PDF, 06 FINISH (PDF finish). 06 sets `button-2`; all others set
  `button-1`. So `button-1`/`button-2` alone collapse five buttons into two (sane-backends issue
  #496), but `target` tells them apart.
- **The values latch.** pixma only stores a new event when `button-1`/`button-2` change, and never
  resets them to 0. A second press of a `button-1` button would be invisible. So after every
  detected press platend closes and reopens the handle, which resets the values (~0.5 s).
  After a scan, a value latched during the scan is not counted as a press; it triggers a reopen
  instead.
- platend numbers the LiDE 400 buttons left to right as on the device: 1 PDF, 2 AUTO SCAN,
  3 COPY, 4 SEND, 5 FINISH (`scanner.button_labels`). The default mapping
  `{"1": "document", "2": "photos"}` makes PDF scan a document and AUTO SCAN scan photos.
  Other backends: button number = N of `button-N`.

To check the mapping on the hardware, watch the log while pressing the buttons:

```
journalctl -u platend -f | grep -E "hardware button pressed|button poll"
# hardware button pressed button=2 target=2 original=…   <- AUTO SCAN
```

### Storage layout

```
<data>/settings.json                         settings + active project
<data>/preview.png|jpg|json                  latest preview, its JPEG and regions
<data>/projects/<id>/project.json            metadata + ordered item list
<data>/projects/<id>/raw/<shot>.png          lossless scan (dpi in pHYs)
<data>/projects/<id>/items/<item>.jpg|png    processed result
<data>/projects/<id>/thumbs/<item>.jpg
<data>/exports/<job>.pdf|zip                 finished exports (temporary, 6 h)
```

`project.json` is written atomically (temp file + fsync + rename). On startup, items that were
`processing` are re-queued, and half-written `.work-*` / `.tmp` files are removed.

## Design rules

- Never lose a scan: raw PNG first, everything else is derived and can be rebuilt.
- Never block the scanner thread on anything but the scanner: no disk I/O, no locks shared with
  HTTP handlers (the progress callback only touches short-lived mutexes and a broadcast channel).
- Do work only when needed: no enumeration while connected, button polling only while idle.
- Keep it boring: JSON files instead of a database, subprocesses instead of an RPC framework, one
  binary, one port.
