# platen developer shortcuts. `make help` lists them.
# worker tests use worker/.venv when it exists (python3 -m venv worker/.venv; pip install -r worker/requirements.txt pytest)
WORKER_PY ?= $(if $(wildcard worker/.venv/bin/python),.venv/bin/python,python3)
# the daemon runs the worker with the venv's python too, if there is one
DEV_PY ?= $(if $(wildcard worker/.venv/bin/python),./worker/.venv/bin/python,python3)

.PHONY: help web daemon build dev mock test check lint release package clean

help:
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  make %-9s %s\n", $$1, $$2}'

web: ## build the web UI into web/dist (embedded into the daemon)
	npm --prefix web ci
	npm --prefix web run build

daemon: ## build the daemon (release)
	cargo build --release

build: web daemon ## build everything

dev: ## run the daemon against a real scanner with a local data dir
	cargo run -- --data-dir ./data --worker ./worker/platen_worker.py --python $(DEV_PY)

mock: web ## whole app with a simulated scanner, no hardware needed (http://localhost:8480)
	npm --prefix web run mock

test: ## all tests: rust, worker, web type-check
	cargo test
	cd worker && $(WORKER_PY) -m pytest -q
	npm --prefix web run check

check: lint test ## everything CI checks

lint: ## rustfmt + clippy (as in CI)
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

release: build ## tarball with binary + worker + packaging + docs in dist/
	$(MAKE) package

package: ## like release, but without building first (expects web/dist and the release binary)
	rm -rf dist/platen && mkdir -p dist/platen
	cp "$$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/release/platend" dist/platen/
	cp -r worker packaging docs README.md LICENSE SECURITY.md dist/platen/
	python3 tools/third_party_licenses.py dist/platen/THIRD_PARTY_LICENSES.md
	rm -rf dist/platen/worker/.venv dist/platen/worker/tests dist/platen/worker/.pytest_cache
	find dist/platen -name __pycache__ -prune -exec rm -rf {} +
	tar -C dist -czf dist/platen-$$(cargo pkgid -p platend | sed 's/.*[#@]//')-linux-$$(uname -m).tar.gz platen
	rm -rf dist/platen
	@ls -la dist/*.tar.gz

clean: ## remove build output (target/, web/dist, dist/)
	cargo clean
	rm -rf web/dist dist
