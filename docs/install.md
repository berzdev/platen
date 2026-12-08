# Installation

## One-line install (recommended)

```sh
curl -fsSL https://raw.githubusercontent.com/berzdev/platen/main/packaging/get.sh | sh
```

`get.sh` downloads the latest release for your machine (x86_64 or aarch64) from GitHub, checks its
SHA-256 against the release's `SHA256SUMS` and runs the bundled `packaging/install.sh` with sudo.
Release binaries need glibc 2.35+ (Ubuntu 22.04, Debian 12 and newer).
Options are passed on:

```sh
curl -fsSL …/get.sh | sh -s -- --no-ocr              # without OCR
curl -fsSL …/get.sh | sh -s -- --version v0.1.0      # a specific release (or PLATEN_VERSION=v0.1.0)
curl -fsSL …/get.sh | sh -s -- --uninstall [--purge]
```

## From a release tarball or a source checkout

```sh
sudo ./packaging/install.sh               # install or upgrade, start the service
sudo ./packaging/install.sh --no-ocr      # skip OCRmyPDF, Ghostscript and language data
sudo ./packaging/install.sh --skip-deps   # don't touch the package manager
sudo ./packaging/install.sh --no-start    # install, but don't enable or start the service
```

The script works on Debian, Ubuntu, Raspberry Pi OS (apt), Fedora (dnf) and Arch (pacman) and
installs:

| What | Where |
|---|---|
| `platend` binary + `worker/` | `/opt/platen` |
| worker's Python packages (OpenCV, numpy, Pillow, img2pdf from PyPI) | venv in `/opt/platen/venv` |
| SANE (`sane-utils` / `sane-backends` / `sane`), Python 3 + venv, Tesseract, OCRmyPDF, Ghostscript, German + English language data, `acl` | system packages |
| systemd service `platend` (user `platen`, groups `scanner` and `lp`, hardened) | `/etc/systemd/system/platend.service` |
| options | `/etc/default/platend` |
| udev rule (scanner access for the `scanner` group) | `/etc/udev/rules.d/70-platen.rules` |
| scans and settings | `/var/lib/platen` |

From a source checkout the script always builds first (`make build` as the user who ran sudo;
needs make, Rust and Node.js 22+); a release tarball contains a ready-built binary. Re-running it
upgrades in place and keeps `/var/lib/platen` and `/etc/default/platend`. After starting the
service it checks that it stays up and answers on its port, and prints the address, the worker's
capabilities and whether a scanner was found. Then open `http://<machine>:8480`.

Without a running systemd (containers, chroots) the script installs everything and prints the
command to start platend by hand.

```sh
systemctl status platend
journalctl -u platend -f                     # logs
sudo /opt/platen/packaging/install.sh --uninstall           # keeps scans, settings and user
sudo /opt/platen/packaging/install.sh --uninstall --purge   # removes everything
```

More OCR languages: `sudo apt install tesseract-ocr-fra tesseract-ocr-ita …` (Fedora
`tesseract-langpack-fra`, Arch `tesseract-data-fra`). They show up in the export dialog after
`systemctl restart platend`.

A data dir outside `/var/lib/platen` (`PLATEN_DATA_DIR` in `/etc/default/platend`) also needs a
systemd drop-in, because the service may only write to `/var/lib/platen`: `sudo systemctl edit
platend`, add `[Service]` and `ReadWritePaths=/srv/scans`.

## Manual installation

You need:

- the `platend` binary (release tarball, or build it, see below),
- SANE: `libsane1` (Debian/Ubuntu), `sane-backends-libs` (Fedora) or `sane` (Arch),
- Python 3.10+ with `opencv`, `numpy`, `Pillow`, `img2pdf` (a venv with
  `pip install -r worker/requirements.txt`, or the distribution packages, see
  [processing.md](processing.md#installation)),
- optional: `tesseract` (text orientation of documents), `ocrmypdf` + language data (searchable
  PDFs).

Copy `platend` and `worker/` into one directory (e.g. `/opt/platen`), point `PLATEN_PYTHON` at the
venv's python, and install the systemd unit and udev rule from `packaging/` by hand.

### Run without installing

```sh
./platend --data-dir ~/scans --worker ./worker/platen_worker.py --python ./venv/bin/python
```

The user needs access to the scanner: if `scanimage -L` lists it for that user, platend finds it
too.

## Options

Every option is also available as an environment variable (systemd: `/etc/default/platend`).

| Option | Env | Default | |
|---|---|---|---|
| `--listen` | `PLATEN_LISTEN` | `0.0.0.0:8480` | use `127.0.0.1:8480` to allow only local access |
| `--data-dir` | `PLATEN_DATA_DIR` | `~/.local/share/platen` (service: `/var/lib/platen`) | |
| `--worker` | `PLATEN_WORKER` | `worker/platen_worker.py` next to the binary | |
| `--python` | `PLATEN_PYTHON` | `python3` (service: `/opt/platen/venv/bin/python`) | interpreter for the worker |
| `--device` | `PLATEN_DEVICE` | the first local scanner | pin a SANE device name from `scanimage -L`, e.g. `pixma:04A91912_123456` or `airscan:e0:…` |
| `--jobs` | `PLATEN_JOBS` | `2` | parallel processing jobs |
| `--allow-host` | `PLATEN_ALLOW_HOST` | | extra host names for the web UI, comma-separated (see Security) |
| | `PLATEN_OCR_TMP` | `/var/tmp` | where OCRmyPDF/Ghostscript put their (large) temporary files |
| | `RUST_LOG` | `info` | e.g. `info,platend=debug` (lists the scanner's SANE options and button polling) |

## Security

platen has **no authentication**: anyone who can reach the port can scan, download and delete
projects. Run it on a trusted network, bind it to `127.0.0.1`, or put a reverse proxy with
authentication (Caddy, nginx, Tailscale) in front of it.

Your own browser can reach the port too, and with it every web page you open. platend defends
against that:

* **DNS rebinding**: it only answers requests whose `Host` is an IP address, `localhost`, this
  machine's hostname (also `<hostname>.local` / `.lan`) or a name from `--allow-host`. Behind a
  reverse proxy or with a Tailscale/DNS name, add that name, e.g.
  `--allow-host scanner.example.org,scanbox.tail1234.ts.net`. Otherwise you get
  *403 unknown host name*.
* **Cross-site requests**: requests that change something (`POST`/`PUT`/`PATCH`/`DELETE`) are
  rejected when the browser sends an `Origin` that is not one of these hosts. Scripts and `curl`
  send no `Origin` and are not affected.

The systemd service runs as the unprivileged user `platen` with a read-only system, no access to
home directories and no devices except USB (see `packaging/systemd/platend.service`).

## Build from source

```sh
# Rust stable, Node 22+; no SANE headers needed (libsane is loaded at run time)
make build            # web UI → web/dist, then cargo build --release (embeds the UI)
make release          # dist/platen-<version>-linux-<arch>.tar.gz
```

`cargo build` without a built UI still works and serves a placeholder page explaining how to
build it.

## Scanner access and troubleshooting

Start with the SANE tools, as the service user: platen sees exactly what they see.

```sh
scanimage -L                                   # as yourself
sudo -u platen scanimage -L                    # as the service
journalctl -u platend -n 50                    # what platend found
```

| Symptom | Check |
|---|---|
| "SANE is not installed" | install `libsane1` / `sane-backends` / `sane`. platend retries every 30 s, no restart needed |
| "no scanner found" | `lsusb` shows the scanner? `scanimage -L` lists it? If not, SANE does not support the model (see the [SANE device list](http://www.sane-project.org/sane-mfgs.html)) or the backend is disabled in `/etc/sane.d/dll.conf`. Some models need a vendor backend (Epson `epkowa`, Brother `brscan`) |
| `scanimage -L` finds it as your user, not as `platen` | permissions: `sudo -u platen scanimage -L`. The installer puts `platen` in the `scanner` group and its udev rule gives that group access to every scanner SANE knows. Re-plug the scanner after installing, or run `sudo udevadm trigger --subsystem-match=usb`. Check with `getfacl /dev/bus/usb/<bus>/<dev>` (bus and device from `lsusb`) |
| "scanner … not found" | the name in `PLATEN_DEVICE` is not in `scanimage -L` (the USB name can change with the port on some backends); remove it to use the first scanner |
| The scanner shows up two or three times | `scanimage -L` lists the same scanner as `pixma:…`, `escl:…` and `airscan:…`: the network backends (sane-airscan, ipp-usb for IPP-over-USB devices) also find it. platen prefers the local backend and never opens more than one. To pick one explicitly, set `PLATEN_DEVICE`. If the local backend no longer sees a device, `ipp-usb` may have claimed it: `systemctl stop ipp-usb` |
| "Device busy" / scanner found but scans fail | another program has the scanner open: a second platen, scanservjs, `saned`, Simple Scan, XSane, or a desktop button daemon (`scanbd`, `insaned`). Only one program can use a USB scanner at a time: `sudo fuser -v /dev/bus/usb/*/*` shows who. Stop it, platen reconnects by itself |
| A scan of the whole bed is refused | a scan larger than 1 GiB (raw) is refused; use a lower dpi or a smaller area |
| Buttons do nothing | the backend may not report buttons (`scanner.buttons` is `0` in `/api/status`). With `RUST_LOG=platend=debug` the log lists the options and every poll. Buttons are only polled while platen is idle and only by the program that has the scanner open (stop `scanbd`) |
| Items fail with "worker unavailable" | `sudo -u platen /opt/platen/venv/bin/python -I /opt/platen/worker/platen_worker.py capabilities` |
| OCR export fails: "Ghostscript rasterizing failed" / "Disk quota exceeded" | `/var/tmp` (or `PLATEN_OCR_TMP`) must be writable with a few GB free (see [processing.md → export-pdf](processing.md#export-pdf)) |
| No OCR option in export | `which ocrmypdf tesseract`; restart the service after installing |
| "Read-only file system" with a custom `PLATEN_DATA_DIR` | the service may only write to `/var/lib/platen` (`ProtectSystem=strict`). Allow your dir with a drop-in: `sudo systemctl edit platend`, add `[Service]` and `ReadWritePaths=/srv/scans`, then `sudo systemctl restart platend` (the platen user needs write access there too) |
| A SCSI scanner is not found by the service | the service may only open USB devices: add `DeviceAllow=char-sg rw` with `sudo systemctl edit platend` |
| *403 unknown host name* | open the UI by IP or hostname, or add the name you use with `PLATEN_ALLOW_HOST` |
| Service does not start | `journalctl -u platend -n 30`; the installer prints this too when the start check fails |
