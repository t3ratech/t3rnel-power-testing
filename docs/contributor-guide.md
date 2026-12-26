# Contributor Guide

## Development Prerequisites

- Rust stable toolchain (edition 2021)
- PostgreSQL 16+ (or Neon connection string)
- Node.js 20+ (for `console/` and optional MCP browser bridges)
- `cargo-deny` for licence and advisory auditing

## Local Verification

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
bash tests/install_sh_test.sh
cd console && npm run typecheck && npm run build
```

## Coding Rules

1. Keep policy, SSRF/IP checks, and crypto logic inside dedicated Rust crates (`gateway`, `core`, `checks`).
2. Keep unit and integration tests deterministic using local fakes and fixtures under `tests/`.
3. Never commit secrets, personal hostnames, or raw production credentials.
4. Keep operator bearer tokens strictly in memory on the browser console (never persist them in web storage).
5. Sign commits with `git commit -s` per the Developer Certificate of Origin in `CONTRIBUTING.md`.
