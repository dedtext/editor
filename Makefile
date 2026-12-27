.PHONY: build install dist run test bench bench-dist lint lint-prose lint-commits lint-rust lint-network lint-windows fmt
build:
	cargo build

# macOS installs an app and links the command to it. Other systems install the command alone.
install:
ifeq ($(shell uname -s),Darwin)
	scripts/macos install
else
	cargo install --path crates/editor --locked
endif
	@bin="$${CARGO_HOME:-$$HOME/.cargo}/bin"; \
	[ -e "$$bin/edit" ] || [ -L "$$bin/edit" ] || ln -s ded "$$bin/edit"

# Builds what other people download, which takes much longer than `install`.
dist:
ifeq ($(shell uname -s),Darwin)
	scripts/macos dist
else
	cargo build --locked --profile dist
endif

run:
	cargo run -- $(or $(FOLDER),.)

test:
	cargo nextest run --workspace --all-features $(NEXTEST_FLAGS)

bench:
	scripts/bench

bench-dist:
	PROFILE=dist scripts/bench

lint: lint-prose lint-commits lint-rust lint-network lint-windows

lint-prose:
	prosecop claude@5,rust --exclude crates/lex/samples .

# Lint the message of each commit that is not on `main`
lint-commits:
	@commits=$$(git rev-list --no-merges main..HEAD) || exit 1; failed=0; \
	for commit in $$commits; do \
		git show -s --format=%B $$commit | scripts/hooks/commit-msg - || failed=1; \
	done; exit $$failed

lint-rust:
	cargo clippy --workspace --all-targets --all-features -- -D warnings

# Lint without `network`
CLIENTS := ureq|wry|gtk|webkit2gtk|webview2-com|objc2-web-kit|native-tls|openssl|rustls|schannel|security-framework
lint-network:
	cargo clippy -p editor --all-targets --no-default-features -- -D warnings
	@for target in aarch64-apple-darwin x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do \
		crates=$$(cargo tree --locked -p editor --no-default-features -e normal --prefix none \
			-f '{p}' --target $$target) || exit 1; \
		if echo "$$crates" | grep -E '^($(CLIENTS)) '; then \
			echo "lint-network: the build without \`network\` links these on $$target"; exit 1; \
		fi; \
	done

# Windows clippy through cargo-xwin.
LLVM_BIN := $(shell brew --prefix llvm 2>/dev/null)/bin
lint-windows:
	@if command -v cargo-xwin >/dev/null && PATH="$(LLVM_BIN):$$PATH" command -v clang-cl >/dev/null; then \
		PATH="$(LLVM_BIN):$$PATH" cargo xwin clippy --target x86_64-pc-windows-msvc \
			--workspace --all-targets --all-features -- -D warnings; \
	else \
		echo "lint-windows: skipped without cargo-xwin and clang-cl"; \
	fi

fmt:
	cargo fmt
