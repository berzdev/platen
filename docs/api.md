# platen HTTP API

The daemon `platend` serves the web UI and this API on one port (default `8480`). All bodies are
JSON. Errors are HTTP 4xx/5xx with `{"error": "<message>"}` (400 bad request, 404 unknown
id, 409 scanner busy, 503 no scanner / worker unavailable, 500 disk or file errors; 403 for a
rejected `Host`/`Origin`, see security in [install.md](install.md)).

This document is the contract between the daemon (`crates/platend`), the worker (`worker/`) and
the web UI (`web/`). Change it first, then the code.

## Coordinates

Positions on the scanner glass are **fractions of the full scan bed**, `0..1`, origin top-left
**of the scan image as the scanner delivers it** (x to the right, y down). Resolution independent:
a region found on a 75 dpi preview is valid for a 600 dpi scan. `corners` are 4 points
`[[x,y],…]` clockwise from top-left of the item (so a rotated photo has a rotated quadrilateral).

The setting `orientation` (`0` or `180`) says how the image is shown to the user: `180` means the
UI shows previews rotated by 180° so they match the user's view of the glass. The daemon and the
worker always work in scanner coordinates; only the UI rotates (and converts mouse input back).
Results (items) are rotated by the worker so content is upright.

## Objects

### Status

```jsonc
{
  "version": "0.1.0",
  "scanner": {
    "connected": true,
    "busy": false,                      // a preview or scan is running
    "id": "pixma:04A91912_123456",      // SANE device name
    "vendor": "CANON", "model": "CanoScan LiDE 400", "kind": "flatbed scanner",
    "resolutions": [75, 150, 300, 600, 1200, 2400, 4800],
    "modes": ["color", "gray"],         // what the device offers (bw is made by the worker from gray)
    "bed_mm": [216.1, 297.0],           // scan area
    "buttons": 5,                       // number of hardware buttons (0 = none)
    "button_labels": {"1": "PDF", "2": "AUTO SCAN"},   // names, when known for the model ({} otherwise)
    "message": null,                    // when not connected: why ("no scanner found", "SANE is not installed …")
    "sane_version": "1.2.1"
  },
  "worker": {"available": true, "ocr": true, "ocr_languages": ["deu", "eng"]},
  "active_project": "k3j9x2ab",         // receives scans from hardware buttons
  "storage": {"path": "/var/lib/platen", "free_bytes": 123456789, "volatile": false},
  "settings": Settings,
  "job": ScanJob | null                 // the running preview/scan, null when idle
}
```

### Settings

```jsonc
{
  "orientation": 180,                   // 0 | 180, see Coordinates
  "auto_preview": true,                 // run a preview when the UI opens / after a scan
  "presets": {                          // defaults per preset
    "document": {"dpi": 300, "color": "color"},   // color: "color" | "gray" | "bw" | "original"
    "photos":   {"dpi": 600, "color": "color"},
    "raw":      {"dpi": 300, "color": "color"}
  },
  "buttons": {"1": "document", "2": "photos"}      // hardware button -> preset (or "preview", "none")
}
```

### Region (detected or user-drawn)

```jsonc
{"kind": "photo" | "document", "corners": [[x,y],[x,y],[x,y],[x,y]], "angle": -2.5, "confidence": 0.93}
```

`angle` is the item's rotation in degrees (informational; `corners` are authoritative).

### Project

```jsonc
{
  "id": "k3j9x2ab", "name": "Urlaub 1998", "created": "…", "updated": "…",
  "preset": "photos",                   // default preset for scans into this project
  "items": [Item],                      // only in GET /api/projects/{id}
  "item_count": 12, "cover": "/files/…/thumbs/…jpg"   // only in lists
}
```

### Item (one result: a photo, a document page or a raw scan)

```jsonc
{
  "id": "a1b2c3d4",
  "shot": "s9t8u7v6",                   // the scan it was cut from (several photos share one shot)
  "kind": "photo" | "document" | "raw",
  "created": "…",
  "state": "processing" | "ready" | "error",
  "error": null,
  "corners": [[x,y]x4] | null,          // region inside the shot, fractions of the SHOT image; null = whole shot / automatic
  "detected_corners": [[x,y]x4] | null, // what the worker found itself when corners is null (documents)
  "rotation": 0,                        // extra user rotation 0|90|180|270, applied after automatic orientation
  "color": "color",                     // "color" | "gray" | "bw" | "original"; null = project/preset default
  "dpi": 600, "width": 3540, "height": 2400,   // of the result image, 0 until processed
  "warnings": [],                       // e.g. "small" (region tiny), "cut" (touches the bed edge)
  "rev": 2,                             // increments on every (re)process
  "image": "/files/<project>/items/<id>.jpg?v=2",   // null until processed (.png for bw)
  "thumb": "/files/<project>/thumbs/<id>.jpg?v=2",
  "raw":   "/files/<project>/raw/<shot>.png"
}
```

### Scan job

```jsonc
{
  "job": "j1k2l3m4",
  "kind": "preview" | "scan",
  "project": "k3j9x2ab" | null,
  "state": "scanning" | "processing" | "done" | "error" | "cancelled",
  "progress": 0.42,                     // of the scanning phase
  "dpi": 600, "area": [x0, y0, x1, y1], // fractions of the bed
  "live": "/api/live.jpg?v=17",         // growing image of the running scan (null before the first rows)
  "shot": "s9t8u7v6" | null,            // scan: the stored raw
  "error": null
}
```

## Events (`GET /api/events`, server-sent events)

| event | data | when |
|---|---|---|
| `status` | Status | on connect, device or settings changes |
| `preview` (on connect) | as below | right after the first `status`, the latest preview (if any), so a reloaded page gets its regions |
| `job` | Scan job | state/progress changes (progress at most ~4/s) |
| `preview` | `{"image": "/api/preview.jpg?v=3", "width", "height", "dpi", "orientation", "regions": [Region], "layout": "photos" \| "document" \| "empty" \| "mixed"}` | a preview finished and was analysed |
| `project` | Project (list form) | created/renamed/changed |
| `project_deleted` | `{"id"}` | |
| `item` | `{"project", "item": Item, "index"}` | new item |
| `item_updated` | `{"project", "item": Item}` | processing state, result, edits |
| `item_deleted` | `{"project", "item": "<id>"}` | |
| `button` | `{"button": 1, "action": "document"}` | a hardware button was pressed |
| `export` | `{"job", "project", "state": "running" \| "done" \| "error", "progress", "download", "error"}` | export progress |
| `error` | `{"message"}` | something the user should see |

A client that misses events (slow connection) gets the stream closed and must reconnect and
reload (`GET /api/status`, the project).

## Endpoints

| Method | Path | Body | Response |
|---|---|---|---|
| GET | `/api/status` | | Status |
| GET | `/api/events` | | SSE |
| PUT | `/api/settings` | partial Settings | Status |
| POST | `/api/preview` | `{"dpi"?: 75}` | 202 Scan job (kind `preview`). Fast scan of the whole bed; the worker detects regions. 409 if busy. |
| GET | `/api/preview.jpg` | | latest preview image (404 before the first) |
| GET | `/api/live.jpg` | | the running scan so far (JPEG, ≤ 1200 px wide, only the rows scanned so far: its height grows; it covers the job's `area`); 404 when idle |
| POST | `/api/projects/{id}/scan` | `{"preset"?: "document" \| "photos" \| "raw", "dpi"?, "color"?, "regions"?: [Region], "area"?: [x0,y0,x1,y1]}` | 202 Scan job. See *Scanning* below. 409 if busy. |
| POST | `/api/scan/cancel` | | 204; the running job ends with state `cancelled` |
| GET | `/api/projects` | | `[Project]` (list form, newest first) |
| POST | `/api/projects` | `{"name"?, "preset"?}` | 201 Project |
| GET | `/api/projects/{id}` | | Project with items |
| PATCH | `/api/projects/{id}` | `{"name"?, "preset"?, "order"?: ["<item id>", …]}` | Project |
| DELETE | `/api/projects/{id}` | | 204 |
| PUT | `/api/active` | `{"project": "<id>" \| null}` | Status |
| PATCH | `/api/projects/{id}/items/{item}` | `{"rotation"?, "corners"?: [[x,y]x4] \| null, "color"?: … \| null}` | Item (reprocessing starts) |
| POST | `/api/projects/{id}/items/{item}/reprocess` | | Item |
| DELETE | `/api/projects/{id}/items/{item}` | | 204 (the raw shot is deleted with its last item) |
| POST | `/api/projects/{id}/export` | `{"format": "pdf" \| "zip", "ocr"?: bool, "languages"?: ["deu"], "items"?: ["<id>", …], "raw"?: bool}` | 202 `{"job"}`; `items` limits the export to a selection |
| GET | `/api/exports/{job}` | | export job |
| GET | `/api/exports/{job}/download` | | the file (`Content-Disposition: attachment`) |
| GET | `/files/{project}/{raw\|items\|thumbs}/{file}` | | stored files; `?download=1` sends `Content-Disposition: attachment` with a readable name |

### Scanning

1. **Preview** (`POST /api/preview`): whole bed at 75 dpi (≈ 640×880 px; the daemon may scan at 150 dpi and scale down, which is
   faster on the LiDE 400). The
   worker's `detect` finds photos or a document. The UI shows the regions and lets the user move,
   add or delete them.
2. **Scan** (`POST /api/projects/{id}/scan`):
   * `photos`: `regions` (default: the regions of the latest preview, kind `photo`). The daemon
     scans only the **bounding box** of all regions plus a 3 mm margin, at `dpi` (default from
     settings), and stores it as one raw shot. Each region becomes one item; its corners are
     converted to fractions of the shot.
   * `document`: one item. `area` (default: the document region of the latest preview, else the
     whole bed) is scanned; the worker crops to the paper, deskews and applies `color`.
   * `raw`: one item, the scanned `area` (default whole bed) untouched except the color mode.
3. While scanning, `job` events report progress and `/api/live.jpg` shows the image growing.
4. The raw scan is written losslessly (`raw/<shot>.png`) **before** processing starts; items then
   go `processing` → `ready`.

Scanning happens at the scanner's speed (measured on the LiDE 400: preview ≈ 10–12 s, A4 at
300 dpi 9–20 s, A4 at 600 dpi ≈ 32 s; the first scan after start adds ≈ 3 s calibration); a
second request while busy gets 409.

## Worker contract (internal)

`python3 -I worker/platen_worker.py <command> …` — one JSON object on stdout; on failure exit code
1 (2 = missing dependency) and `{"error": "…"}` as the last stdout line. Logs go to stderr.

* `capabilities` → `{"available": true, "ocr": bool, "ocr_languages": […], "version": "…"}`
* `detect --input preview.png --dpi 75 [--background empty.png]` →
  `{"regions": [Region], "layout": "photos" | "document" | "empty" | "mixed"}`. Corners are fractions
  of the input image. `--background` is an optional preview of the empty bed (lid closed), used
  to separate white photo borders from the white lid.
* `process --input RAW.png --output-dir DIR --name NAME --kind photo|document|raw
   [--corners JSON] [--color color|gray|bw|original] [--rotation 0|90|180|270] --dpi N` →
  `{"image": "DIR/NAME.jpg|.png", "thumb": "DIR/NAME.thumb.jpg", "width", "height", "dpi",
    "corners": [[x,y]x4] | null, "warnings": […]}`. `corners` (fractions of the input) are the
  region to cut out; for `document` without corners the worker finds the paper itself and returns
  what it used. Output is upright (photos: no automatic rotation except the 90° steps implied by
  the corner order; documents: text orientation detection).
* `export-pdf --list pages.json --output OUT.pdf [--title T] [--ocr --languages deu+eng]` → progress
  lines `{"progress": x}` then `{"done": true, "output": …}` (same as folio).
