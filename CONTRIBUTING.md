# Contributing to T3rnel Power Testing

Thank you for contributing to T3rnel Power Testing.

## Developer Certificate of Origin (DCO)

Every commit in a pull request must carry a `Signed-off-by` line certifying that you have the right to submit the contribution under the project's Apache-2.0 licence:

```bash
git commit -s -m "your commit message"
```

This adds:

```text
Signed-off-by: Your Name <you@example.com>
```

## Development Checks

Run before opening a pull request:

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cd console && npm run typecheck && npm run build
```

Keep tests offline/deterministic using fixtures or local fakes under `tests/`. Never commit credentials, private hostnames, or customer data.
