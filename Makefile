PREFIX ?= $(HOME)/.local
UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Darwin)
BREW_PREFIX := $(shell brew --prefix 2>/dev/null || printf '/opt/homebrew')
export PATH := $(BREW_PREFIX)/opt/coreutils/libexec/gnubin:$(BREW_PREFIX)/opt/findutils/libexec/gnubin:$(BREW_PREFIX)/bin:$(PATH)
export TMPDIR := /private/tmp
endif

.PHONY: install install-macos test check check-rust portability-check gesture-transport-check
gesture-transport-check:
	python3 tests/gesture-transport
install:
	./packaging/install

install-macos:
	./packaging/install-macos

check-rust:
	@if command -v cargo >/dev/null 2>&1; then \
		cargo test --manifest-path crates/aw-tui/Cargo.toml; \
		cargo clippy --manifest-path crates/aw-tui/Cargo.toml --all-targets -- -D warnings; \
	else \
		printf 'Skipping check-rust: cargo not found in PATH\n'; \
	fi

test:
	python3 -m unittest tests/test_agy_and_sessions.py
	python3 -m unittest tests/test_freehand.py
	python3 -m unittest tests/test_freehand_acp.py
	python3 -m unittest tests/test_macos_app.py
	python3 -m unittest tests/test_feature_workflow.py
	python3 tests/test_hydrogen_verifier.py
	python3 tests/measurement
	python3 tests/dream-statistics
	python3 tests/dispatcher-readiness
	python3 tests/dream-compare
	python3 tests/dispatch-ready
	python3 tests/budget
	python3 tests/dream
	python3 tests/dream-capture
	python3 tests/provider-slots
	python3 tests/monitor-lock
	python3 tests/provider-adapters
	python3 tests/telemetry
	./tests/shadow
	./tests/benchmark
	./tests/sessions
	./tests/routing
	./tests/menu
	./tests/models
	./tests/layouts
	./tests/desktop-layout
	./tests/model-policy
	./tests/live-config
	./tests/assignments
	./tests/agent-controls
	./tests/empty-repository
	./tests/gestures
	python3 tests/gesture-camera
	bash ./tests/run
	bash ./tests/catalog
	bash ./tests/manager-tree
	bash ./tests/panel-theme
	bash ./tests/macos-lock
	bash ./tests/pillar-mode

check: test check-rust
	bash -n bin/agent-workspaces lib/core.sh packaging/install packaging/migrate packaging/rollback tests/run tests/catalog tests/manager-tree tests/panel-theme tests/macos-lock tests/pillar-mode
ifeq ($(UNAME_S),Darwin)
	plutil -lint -s compat/macos/dev.agent-workspaces.usage.plist
endif

portability-check:
	command -v rg >/dev/null
	bash -n bin/agent-workspaces lib/core.sh packaging/install-macos compat/portable/*
	jq -e . config/config.json config/providers/*.json >/dev/null
	! rg -n --glob '!config/repos/**' '/home/[^/]+|colombus|trading-system' README.md LICENSE config bin lib packaging/install-macos compat/portable
