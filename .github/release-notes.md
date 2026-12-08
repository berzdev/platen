{{HIGHLIGHTS}}

## Install

On Debian, Ubuntu, Raspberry Pi OS, Fedora or Arch (x86_64 or aarch64):

```sh
curl -fsSL https://raw.githubusercontent.com/berzdev/platen/main/packaging/get.sh | sh
```

It downloads the tarball for your machine, checks its SHA-256 and runs the bundled installer with
sudo: system packages, a Python venv for the image-processing worker, the `platend` service and
the udev rule for scanner access. Then open `http://<machine>:8480`. Re-run it to upgrade; your scans stay.

Or by hand:

```sh
tar -xzf platen-{{VERSION}}-linux-$(uname -m).tar.gz
sudo ./platen/packaging/install.sh          # --no-ocr, --skip-deps, --uninstall: see --help
```

Needs glibc 2.35+ (Ubuntu 22.04, Debian 12 and newer). Details: [docs/install.md](https://github.com/berzdev/platen/blob/{{TAG}}/docs/install.md).

## Checksums (SHA-256)

```
{{CHECKSUMS}}
```
