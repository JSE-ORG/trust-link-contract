.PHONY: help build build-wasm test test-all fmt clippy bench clean check check-error-codes docs-link-check malware-check doc audit indexer-test xtask-test \
	testnet testnet-reset testnet-stop fuzz-build fuzz fuzz-check setup hooks-uninstall

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort | awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-20s\033[0m %s\n", $$1, $$2}'

build: ## Build all contracts (lib target, cross-platform)
	cargo build --lib --release

build-debug: ## Build all contracts in debug mode
	cargo build --lib

build-wasm: ## Build contract wasm for deployment (requires stellar-cli v30+)
	stellar contract build --package trustlink-escrow

test: ## Run unit tests only (lib target, cross-platform)
	cargo test --lib

test-all: ## Run every test target: unit tests plus contracts/escrow/tests/ integration suites
	cargo test --tests --features trustlink-escrow/testutils

test-verbose: ## Run unit tests with output
	cargo test --lib -- --nocapture

fmt: ## Format all code
	cargo fmt --all

fmt-check: ## Check formatting without modifying files
	cargo fmt --all -- --check

# Pedantic lints that conflict with Soroban conventions rather than flag bugs:
# - needless_pass_by_value: #[contractimpl] entry points must take Env/Address by value.
# - missing_errors_doc: every entry point returns ContractError; codes are documented in errors.rs.
# - must_use_candidate: fires on every read-only contract query.
# - wildcard_imports: modules intentionally share the crate prelude via `use crate::*`.
CLIPPY_PEDANTIC_ALLOW := \
	-A clippy::needless_pass_by_value \
	-A clippy::missing_errors_doc \
	-A clippy::must_use_candidate \
	-A clippy::wildcard_imports

# Panic-free contract code policy (CONTRIBUTING.md "Panic-Free Contract Code
# Policy"): production code must never panic. `--lib` doesn't compile
# `#[cfg(test)]` or `#[cfg(any(test, feature = "testutils"))]` items, so these
# restriction lints only ever see non-test code and can be enabled
# unconditionally here. `clippy::unwrap_used` (not `unwrap_in_result`, which
# only fires on Result-unwraps inside a Result-returning fn and misses plain
# Option::unwrap() entirely) catches every unwrap() on both Option and
# Result regardless of the enclosing function's return type.
CLIPPY_PANIC_FREE := \
	-W clippy::unwrap_used \
	-W clippy::expect_used \
	-W clippy::panic

# Canonical lint scope (issue #1102): this is the ONLY clippy command that
# gates this repository. Both .githooks/pre-commit and .github/workflows/ci.yml
# run it via `make clippy`, so a commit that passes locally passes in CI.
clippy: ## Run clippy lints, including clippy::pedantic + the panic-free restriction lints (canonical scope, used by hook and CI)
	cargo clippy --lib -- -D warnings -W clippy::pedantic $(CLIPPY_PEDANTIC_ALLOW) $(CLIPPY_PANIC_FREE)

check: fmt-check clippy test check-error-codes docs-link-check malware-check ## Run all checks (fmt + clippy + test + error-code drift + docs links + malware guard)

bench: ## Run benchmarks (if available)
	cargo test --release -- --ignored

bench-gas: ## Fail if any gas_profile metric regressed >5% versus the committed baseline
	python3 scripts/check_gas_regression.py

bench-gas-update: ## Refresh contracts/escrow/gas_baseline.json from a local gas-profile run
	python3 scripts/check_gas_regression.py --update

fuzz-check: ## Type-check every fuzz target on stable (no cargo-fuzz needed)
	cargo check --manifest-path contracts/escrow/fuzz/Cargo.toml --all-targets

fuzz-build: ## Compile every fuzz target (requires nightly + cargo-fuzz)
	cd contracts/escrow && cargo fuzz build --release

fuzz: ## Run every fuzz target for FUZZ_TIME seconds each (default 60)
	cd contracts/escrow && for t in $$(cargo fuzz list); do \
		echo "fuzzing $$t"; \
		cargo fuzz run --release $$t -- -max_total_time=$${FUZZ_TIME:-60} || exit 1; \
	done

clean: ## Clean build artifacts
	cargo clean

check-error-codes: ## Verify errors.rs and bindings/src/errors.ts agree
	node scripts/check-error-codes.mjs

docs-link-check: ## Verify required resolver documentation links
	node scripts/check-resolver-links.mjs

malware-check: ## Scan the tree for malicious / obfuscated code and committed binaries
	node scripts/scan-malware.mjs

doc: ## Generate and open documentation
	cargo doc --open

audit: ## Run cargo audit for security vulnerabilities
	cargo audit 2>/dev/null || echo "Install cargo-audit: cargo install cargo-audit"

# Contract-specific targets
build-escrow: ## Build only the escrow contract
	cargo build --lib --release -p escrow

test-escrow: ## Test only the escrow contract
	cargo test --lib -p escrow

test-escrow-verbose: ## Test escrow contract with output
	cargo test --lib -p escrow -- --nocapture

# Bindings
bindings: ## Generate TypeScript bindings
	cd bindings && npm run build

bindings-test: ## Test TypeScript bindings
	cd bindings && npm test

bindings-install: ## Install bindings dependencies
	cd bindings && npm install

# Indexer
indexer-test: ## Typecheck and test the event indexer
	cd indexer && npm run typecheck && npm test

# Developer CLI (xtask is its own workspace, so root cargo test does not reach it)
xtask-test: ## Test the cargo xtask developer CLI
	cd xtask && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

# Detect Docker Compose v1 vs v2
DOCKER_COMPOSE := $(shell docker compose version >/dev/null 2>&1 && echo "docker compose" || echo "docker-compose")

# Docker
docker-up: ## Start local Stellar network
	$(DOCKER_COMPOSE) up -d

docker-down: ## Stop local Stellar network
	$(DOCKER_COMPOSE) down

# Local devnet
testnet: ## Start local devnet, deploy the contract and seed test escrows
	./scripts/start-testnet.sh

testnet-reset: ## Recreate the local devnet from scratch
	./scripts/start-testnet.sh --reset

testnet-stop: ## Stop and remove the local devnet container
	./scripts/start-testnet.sh --stop

# Git hooks
setup: bindings-install build test hooks-install ## Full project setup (install + build + test + git hooks)
	@echo "Setup complete!"

hooks-install: ## Install pre-commit git hooks
	@echo "Installing git hooks..."
	@chmod +x .githooks/pre-commit
	@git config core.hooksPath .githooks
	@echo "Git hooks installed successfully."
	@echo "Pre-commit hook will run 'make fmt-check' and 'make clippy' on each commit."

hooks-uninstall: ## Uninstall git hooks
	@git config --unset core.hooksPath
	@echo "Git hooks uninstalled. Using default .git/hooks/ directory."
# End-to-End integration tests across a running Stellar network (devnet or testnet).
# Excluded from CI due to external network and container dependencies; see CONTRIBUTING.md and .github/workflows/ci.yml.
# Prerequisites: stellar CLI, jq, and a running network (`make testnet` or testnet).
.PHONY: e2e
e2e: ## Run end-to-end integration scripts against localnet or testnet
	./e2e/01_setup_and_deploy.sh
	./e2e/02_happy_path.sh
	./e2e/03_dispute_path.sh
	./e2e/04_cancel_path.sh
