#!/usr/bin/env python3
"""Write THIRD_PARTY_LICENSES.md for a platen release.

The platend binary contains code of many Rust crates and, through the embedded web UI, a few npm
packages. Their licenses (MIT, Apache-2.0, BSD, ...) require shipping their notices with the
binary. This collects them:

* Rust: every crate reachable from platend through normal (not build-only or dev) dependencies on
  the target platform, with the license files from the crate's source in the cargo registry.
* Web: web/dist/third-party-licenses.txt, written by the vite build (see web/vite.config.ts).

Usage: tools/third_party_licenses.py [OUTPUT] [--target TRIPLE]   (default: stdout, host target)
Needs `cargo` and a built web UI (`make web`).
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MIT_TEXT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software
and associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES
OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""

LICENSE_FILE = re.compile(r"^(licen[cs]e|copying|notice|copyright)([-_.].*)?$", re.I)


def host_target() -> str:
    out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    return next(line.split(": ", 1)[1] for line in out.splitlines() if line.startswith("host: "))


def shipped_crates(target: str) -> list[dict]:
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
    )
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = next(p["id"] for p in meta["packages"] if p["name"] == "platend")
    seen, todo = set(), [root]
    while todo:
        node = nodes[todo.pop()]
        for dep in node["deps"]:
            # kind None = normal dependency; "build"/"dev" never end up in the binary
            if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    crates = [packages[i] for i in seen if packages[i]["source"]]  # skip our own workspace crates
    return sorted(crates, key=lambda p: (p["name"], p["version"]))


def license_texts(pkg: dict) -> list[tuple[str, str]]:
    src = Path(pkg["manifest_path"]).parent
    files = sorted(f for f in src.iterdir() if f.is_file() and LICENSE_FILE.match(f.name))
    if pkg.get("license_file"):
        f = src / pkg["license_file"]
        if f.is_file() and f not in files:
            files.append(f)
    return [(f.name, f.read_text(encoding="utf-8", errors="replace").strip()) for f in files]


def main() -> int:
    args = sys.argv[1:]
    target = host_target()
    if "--target" in args:
        i = args.index("--target")
        target = args[i + 1]
        del args[i : i + 2]
    if args and args[0] in ("-h", "--help"):
        print(__doc__)
        return 0
    out_path = Path(args[0]) if args else None

    crates = shipped_crates(target)
    lines = [
        "# Third-party licenses",
        "",
        "platen itself is licensed under Apache-2.0 (see LICENSE). The `platend` binary also contains",
        f"the following software ({len(crates)} Rust crates for `{target}` and the npm packages of the",
        "embedded web UI). platen does not ship SANE, OpenCV, Tesseract, OCRmyPDF or Ghostscript:",
        "platend loads the system's libsane at run time and the worker uses the programs installed",
        "on the system.",
        "",
        "## Rust crates",
        "",
        "| Crate | Version | License |",
        "|---|---|---|",
    ]
    lines += [f"| {p['name']} | {p['version']} | {p.get('license') or 'see below'} |" for p in crates]
    missing = []
    first_seen: dict[str, str] = {}  # identical texts (the Apache-2.0 text, ...) are printed once
    for p in crates:
        crate = f"{p['name']} {p['version']}"
        lines += ["", f"### {crate}", ""]
        texts = license_texts(p)
        if not texts and (p.get("license") or "").strip() == "MIT":
            # the crate declares MIT but ships no file: the standard text with its authors
            missing.append(p["name"])
            holders = ", ".join(a.split(" <")[0] for a in p.get("authors") or []) or "the authors"
            texts = [("MIT (standard text, the crate ships no license file)",
                      f"Copyright (c) {holders}\n\n{MIT_TEXT}")]
        elif not texts:
            missing.append(p["name"])
            lines.append(f"License: {p.get('license')}. The crate ships no license file; "
                         f"see {p.get('repository') or 'https://crates.io/crates/' + p['name']}.")
        for name, text in texts:
            key = re.sub(r"\s+", " ", text)
            if key in first_seen:
                lines += [f"`{name}`: same text as in {first_seen[key]} above.", ""]
                continue
            first_seen[key] = crate
            lines += [f"`{name}`", "", "```text", text, "```", ""]

    lines += ["", "## Web UI (npm packages)", ""]
    web = ROOT / "web" / "dist" / "third-party-licenses.txt"
    if web.is_file():
        lines += ["```text", web.read_text(encoding="utf-8").strip(), "```"]
    else:
        print("warning: web/dist/third-party-licenses.txt missing, run `make web` first",
              file=sys.stderr)
        lines.append("(web UI not built)")

    text = "\n".join(lines) + "\n"
    if out_path:
        out_path.write_text(text, encoding="utf-8")
        print(f"{out_path}: {len(crates)} crates", file=sys.stderr)
    else:
        sys.stdout.write(text)
    if missing:
        print("note: no license file in: " + ", ".join(missing), file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
