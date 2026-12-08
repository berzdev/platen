# platen web UI

The browser front end of platen: Svelte 5 (runes), Vite, TypeScript, no runtime dependencies besides
Svelte. `web/dist` is embedded into `platend` at build time, so the daemon serves the UI and the API
on one port. The contract with the daemon is [api.md](api.md).

<img src="images/screenshot-dark.png" alt="platen, dark theme" width="860">

| light, a region selected | mobile |
|---|---|
| <img src="images/screenshot-light.png" alt="platen, light theme" width="520"> | <img src="images/screenshot-mobile.png" alt="platen on a phone" width="200"> |

## Develop

```sh
cd web
npm install
npm run mock          # mock daemon on :8480 (PORT=… to change), serves web/dist as well
npm run dev           # Vite on :5173, proxies /api and /files to the mock
PLATEN_API=http://scanner-host:8480 npm run dev    # …or to a real platend
npm run check         # svelte-check, must report 0 errors / 0 warnings
npm run build         # web/dist (+ third-party-licenses.txt), then rebuild platend to embed it
```

`npm run preview` (after a build) proxies the same way, handy for testing the built bundle against a
real daemon. platend checks `Host`/`Origin`; `localhost` is allowed, so the Vite proxy works.

## Structure

```
web/
  index.html            theme-color meta, mounts src/main.ts
  src/
    main.ts             mounts App, applies the theme
    App.svelte          layout (projects | bed + scan bar | items), global shortcuts, dialogs
    app.css             design tokens (dark default, light via prefers-color-scheme or data-theme),
                        buttons, segmented controls, switches, kbd, shared animations
    lib/
      types.ts          the API objects from api.md
      api.ts            typed fetch client, ApiError (status 0 = network)
      store.svelte.ts   all app state ($state) + SSE handling + actions
      geometry.ts       coordinates, orientation, region maths, time/size estimate
      i18n.svelte.ts    English + German (the German table is typed against the English keys)
    components/
      TopBar            brand, scanner pill (model + state / progress), help, settings
      ProjectList       projects with cover, rename, delete; marks the "scanner buttons" project
      Bed               the glass: preview, editable regions, live scan, HUD
      ScanBar           preset / colour / dpi + estimate, the shutter button, Preview
      ScanOptions       the three option groups (desktop bar and mobile sheet share them)
      ItemGrid          results: thumbnails, multi-select, drag-and-drop order, hover actions
      ItemViewer        full-screen viewer: zoom/pan, colour override, rotate, crop, downloads
      CropEditor        four-corner editor on the raw shot
      ExportDialog      PDF (OCR, languages) or ZIP (optionally with raws), progress, auto-download
      SettingsDrawer    scanner info, orientation, auto-preview, preset defaults, buttons, app
      Shortcuts, Modal (dialog / drawer / sheet / full), Toasts, Icon, Logo, ScannerArt
  mock/server.mjs       zero-dependency mock of platend (see below)
```

## State (`lib/store.svelte.ts`)

One `$state` object, `app`, holds everything the components read: `status`, `online` (SSE
connected), `projects`, `project` (the active one, with items), `preset`, `preview`, `regions` (the
editable copies, each with a `uid`), `selRegion`, `scanned`, `job` (+ `jobStarted`, `jobRate`),
`exports`, `selected` (item ids), `toasts`, `learning`, `lastButton`, `theme`.

* **Loading.** `connect()` opens `/api/events`. Every (re)connect runs `refreshAll()`:
  `GET /api/status`, the project list and the active project, so missed events are resynced.
* **Events** update the state in place: `status`, `job`, `preview`, `project`, `project_deleted`,
  `item`, `item_updated`, `item_deleted`, `button`, `export`, `error`.
* **Optimistic edits.** Item rotation / corners / colour, deletes, reordering and settings change
  the state first and reload (`rollback`) when the daemon refuses. Settings are merged and sent
  debounced as one `PUT /api/settings` (the daemon merges nested objects and rejects unknown keys).
* **Running job.** `status.job` is adopted on load and on `status` events, so a reloaded page shows
  the running preview/scan again. `job` events stay authoritative for a job already followed.
* **Auto-preview** (`settings.auto_preview`): on page load only when the daemon has **no** preview
  yet (it replays the latest `preview` right after the first `status`; the UI waits ≤ 0.8 s for it),
  and after a scan **this client** started (`ownJobs`). Other tabs and visitors do not trigger scans.
* **Preview replay.** A replayed preview with the same image URL keeps the user's edited regions
  (reconnects); the "looks like a document – switch?" suggestion is only shown for a preview that
  ran while the page watched.

## Coordinates and orientation

The API speaks scanner coordinates (fractions of the bed, origin top-left of the scanner image).
With `orientation: 180` the UI shows images rotated; `geometry.orient()` maps both ways (a 180° turn
is its own inverse and keeps clockwise order). Region editing, pointer input and arrow keys are
converted; the live scan layer and the preview are rotated with CSS.

* Photo items' corners come from the daemon ordered clockwise from the **user's** top-left; the
  crop editor keeps that order (it decides the 90° steps). Documents' `detected_corners` come in
  scanner order; `userCorners()` re-starts them at the user's top-left so the "top left" marker
  makes sense (the worker auto-orients documents anyway).
* The crop editor starts from `corners`, else `detected_corners`, else the whole shot.

## The bed (`Bed.svelte`)

* Regions of the current preset are SVG polygons: drag to move, corner handles, a rotate handle
  (Shift = 15° steps), × to remove, drag on empty glass to draw. Keyboard: Tab to a region, arrows
  (Shift = more), Q/E rotate, Del. Number badges follow the user's reading order and are clamped
  inside the frame; handles at the glass edge move inward.
* The hint pill sits at the top, or at the bottom when a region lies under it; on phones only its
  first two parts are shown.
* **Live scan.** `/api/live.jpg` contains only the rows scanned so far and spans `job.area`. It is
  drawn at the area's position at 100 % width with its natural aspect ratio, so it grows down the
  area (up, for orientation 180) as rows arrive. The light bar sits on the edge of the loaded image.
  The HUD moves to the top under orientation 180 so it does not cover the first rows.
* **Time left.** While progress is 0 (the LiDE 400 warms up ≈ 5 s) the HUD says "Warming up"; the
  rate is measured from the first progress > 0, before 5 % of measured progress the model estimate
  is used.

## Estimates (`geometry.estimate`)

Seconds for the whole bed per dpi, measured on the LiDE 400: preview (75 dpi, scanned at 150) ≈ 12 s,
300 dpi ≈ 15 s, 600 dpi ≈ 33 s (A4 ≈ 32 s), higher values extrapolated. A fixed 3 s overhead, the
rest scales with the scanned area fraction. Size: pixels at the dpi, JPEG ≈ 1:12. The photos estimate
uses the bounding box of the regions + 3 mm, like the daemon.

## Hardware buttons

`status.scanner.buttons` rows, named by `button_labels` (LiDE 400: PDF, AUTO SCAN, COPY, SEND,
FINISH), each with an action (preset, preview, nothing). **Learn mode** ("Which button is which?"):
the daemon sends a `button` event for every press, also for `none`, so the UI only switches buttons
that have an action to `none` while listening (nothing scans) and writes back exactly those; with
nothing mapped it writes nothing. A press lights its row and focuses its action. Leaving the drawer
or the page restores the mapping (`pagehide` keepalive, and `localStorage` as a fallback for the next
load). Outside learn mode a press shows a toast.

## Keyboard

| Key | Bed | Viewer |
|---|---|---|
| Space | scan | |
| P | preview | |
| 1 / 2 / 3 | preset photos / document / raw | (1 = 100 %) |
| Esc | close dialog, cancel scan, deselect | close / leave crop |
| Del | delete region or selected items | delete item |
| arrows, Q/E | move / rotate the focused region | ← → previous / next |
| R, O, + − 0 | | rotate, original, zoom |
| ? | shortcuts | |

Space after a mouse click on a button still scans (the click's focus is ignored); keyboard focus
keeps normal button behaviour. Ctrl/Shift-click select items.

## Persistence in the browser

`localStorage`: `platen.lang`, `platen.theme`, `platen.exportFormat`, `platen.ocr`, `platen.langs`,
`platen.learnRestore` (button mapping to restore after an interrupted learn mode). Everything else
lives in the daemon.

## Mock daemon (`mock/server.mjs`)

Implements api.md in memory, no dependencies. A CanoScan LiDE 400 with 5 labelled buttons,
orientation 180. The glass holds scenes drawn as the user sees them and turned by 180° into scanner
coordinates: a white lid with texture and darker sensor-end columns, photos with white borders, sheen
and soft shadows, a sticky note; a letter; photos with one touching the edge and a tiny one.

* A stored preview exists at start and is replayed after `status` on every SSE connect
  (`MOCK_NO_PREVIEW=1`: none, so the UI's auto-preview runs).
* Jobs: ≈ 5 s warm-up at 0 %, then rows at the real speed; everything divided by `MOCK_SPEEDUP`
  (default 4). `status.job` carries the running job; the live image refreshes ~2×/s.
* Items go `processing` → `ready`; some get `cut`/`small`, every 9th fails once. Documents have
  `corners: null` and `detected_corners`.
* `PUT /api/settings` validates like platend (400 on unknown keys, merges nested objects).
* Buttons: keys 1–5 in the terminal, or `curl -X POST localhost:8480/mock/button/3`;
  `MOCK_BUTTONS=1` presses random ones. `u` or `/mock/unplug` · `/mock/plug` toggles the scanner.
* Images are SVG whatever the extension; exports are tiny dummy files.

## API notes

Things the UI relies on that are easy to break in the daemon:

* the `preview` replay right after the first `status` (otherwise every page load previews again);
* `status.job` while a job runs; `job.area` in bed fractions; `live` changing its `?v=` when the
  image changes;
* `button` events for presses mapped to `none` (learn mode);
* `Content-Disposition: attachment` on export downloads and `?download=1` file links.
