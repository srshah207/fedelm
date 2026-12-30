## Summary

Describe the user-facing change and why it matters.

## Verification Checklist

- [ ] Strict TDD followed (failing test observed before production fix)
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes
- [ ] `cargo run -p app-tui --example render_screenshots` updated if UI changed
- [ ] `cargo deny check` exits `0`
- [ ] `gitleaks dir --config .gitleaks.toml --no-banner --redact .` reports `0` leaks
- [ ] Zero real credentials, portal URLs, or API keys in code, fixtures, or snapshots
- [ ] `CHANGELOG.md` updated for user-facing changes
