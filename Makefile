# Common tasks for the harpia compiler. `make help` lists them.

HARPIA := ./target/debug/harpia
FILE  ?= examples/fizzbuzz.hp

.DEFAULT_GOAL := help
.PHONY: help build release test fmt fmt-check clippy check sanitize run tokens ast hir emit-c bless examples clean

help: ## Show this help
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-10s %s\n", $$1, $$2}'

build: ## Build the compiler (debug)
	cargo build

release: ## Build the compiler (release)
	cargo build --release

test: ## Run unit and golden tests
	cargo test

fmt: ## Format the code
	cargo fmt

fmt-check: ## Check formatting
	cargo fmt --check

clippy: ## Lint; must be warning-free
	cargo clippy --all-targets -- -D warnings

check: fmt-check clippy test ## Everything a pull request needs

run: build ## Compile and run FILE (default: examples/fizzbuzz.hp)
	$(HARPIA) run $(FILE)

tokens: build ## Print the tokens of FILE
	$(HARPIA) inspect $(FILE) --tokens

ast: build ## Print the AST of FILE
	$(HARPIA) inspect $(FILE) --ast

hir: build ## Print the HIR of FILE
	$(HARPIA) inspect $(FILE) --hir

emit-c: build ## Print the C generated for FILE
	$(HARPIA) inspect $(FILE) --emit-c

sanitize: ## Run the run tests with AddressSanitizer, UBSan and leak detection (needs clang)
	HARPIA_CC=clang HARPIA_CFLAGS="-g -fsanitize=address,undefined -fno-sanitize-recover=undefined" \
		ASAN_OPTIONS=detect_leaks=1 cargo test --test golden --test modules --test native

bless: ## Regenerate golden files; review `git diff tests/` afterwards
	HARPIA_BLESS=1 cargo test --test golden

examples: build ## Run every program in examples/ (those reading input get none)
	@for f in examples/*.hp; do echo "== $$f"; $(HARPIA) run $$f < /dev/null || exit 1; done

clean: ## Remove build output
	cargo clean
