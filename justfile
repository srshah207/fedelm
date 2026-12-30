# Productivity task runner (install `just` via `winget install Casey.Just` / `brew install just`).

default:
    @just --list

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all -- --check

lint:
    cargo clippy --workspace --all-targets -- -D warnings

test:
    cargo test --workspace

check:
    cargo check --workspace --all-targets

deny:
    cargo deny check

secrets:
    gitleaks dir --config .gitleaks.toml .

cov:
    cargo llvm-cov --workspace --summary-only

verify: fmt-check lint test check deny secrets
