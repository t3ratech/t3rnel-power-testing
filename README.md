# T3rnel Power Testing

> **Let AI test your whole app.** T3rnel Power Testing runs your use cases, looks for what you missed, and gives you the steps, the proof and a suggested fix for each problem. It runs on your own Linux computer with your own AI model. The free plan covers one project.
>
> [Get started](https://power-testing.t3ratech.co.zw/docs) · [Prices](https://power-testing.t3ratech.co.zw/pricing) · [Benchmark](https://power-testing.t3ratech.co.zw/benchmark)

**An autonomous, multi-agent quality platform for websites, mobile apps, APIs, MCP servers, and messaging channels.** Give it a project's specs and target surfaces and it maps flows, executes cross-surface journeys, proves findings across independent contexts, compiles mutation-checked regression suites, and evaluates an explicit readiness gate.

## Install

Linux (x86-64 or ARM), with PostgreSQL 16 or newer:

```bash
curl -fsSL https://raw.githubusercontent.com/t3ratech/t3rnel-power-testing/main/scripts/install.sh | bash
```

The installer checks the SHA-512 of the download and its signature, with [minisign](https://jedisct1.github.io/minisign/) or OpenSSL 3. It then prints what to set before the first start. `.deb` and `.rpm` packages are on the [releases page](https://github.com/t3ratech/t3rnel-power-testing/releases). On other systems, use the container image or build from source.

| With | How |
|---|---|
| Homebrew on Linux | `brew install t3ratech/tap/t3pt` |
| Docker, one command (from 0.1.9) | `t3pt up` starts the engine, its database and a demo shop with planted faults, with secrets made on your machine. With `T3PT_LLM_API_KEY` set it also tests the shop and tells you what it found. For another provider than OpenAI also set `T3PT_LLM_BASE_URL`, `T3PT_MODEL_FAST`, `T3PT_MODEL_REASONING` and `T3PT_MODEL_VISION` |
| Docker, with your own secrets | Set `T3PT_PG_PASSWORD`, `T3PT_API_TOKEN` and `T3PT_VAULT_MASTER_KEY`, then `docker compose -f packaging/docker-compose.yml up -d` |
| Kubernetes | `helm install t3pt oci://ghcr.io/t3ratech/charts/t3pt`, with a secret named `t3pt-secrets` that holds `DATABASE_URL`, `T3PT_API_TOKEN` and `T3PT_VAULT_MASTER_KEY` |
| A network without internet | Run `scripts/offline-bundle.sh <version>` where there is internet, carry the file across, unpack it and run `./start.sh` with the same three settings as Docker. Point `T3PT_LLM_BASE_URL` at a model inside your network |

The container image, `ghcr.io/t3ratech/t3pt`, has a browser in it for testing websites. Everything else needs one on the same computer.

## Look at one website quickly

`t3pt-audit` opens a public website in Chrome as a visitor would and prints confirmed problems with evidence, steps and a fix. It uses fixed checks and needs no server, database or AI model.

```bash
cargo run --release -p t3pt-audit -- check https://example.com
```

The options and the limits it keeps to are in the [CLI reference](docs/cli-reference.md#t3pt-audit).

`t3pt-audit extension <dir> --headed` does the same for an unpacked browser extension: it reads the manifest, loads the extension into Chrome and opens each of its pages.

## See findings in your editor

| Editor | How |
|---|---|
| VS Code, Cursor, Windsurf | Download the `.vsix` file from the [releases page](https://github.com/t3ratech/t3rnel-power-testing/releases) and choose **Install from VSIX** |
| JetBrains IDEs | Download `t3rnel-power-testing-jetbrains` there and choose **Install Plugin from Disk** |
| Zed | [`packaging/editors/zed`](packaging/editors/zed) gives its agent the engine's tools; choose **Install Dev Extension** |

They read from your own engine and send nothing anywhere else.

## Use it from an AI assistant

`t3pt-mcp` is an MCP server (stdio). It lets Claude Code, Codex, Cursor, Gemini CLI, VS Code and other MCP clients start test runs and read the findings. It talks to the t3pt server on your own computer, so install and start that first, then add:

```json
{
  "mcpServers": {
    "t3pt": {
      "command": "npx",
      "args": ["-y", "@t3ratech/t3pt-mcp"],
      "env": { "T3PT_API": "http://127.0.0.1:8080" }
    }
  }
}
```

The installer above also puts `t3pt-mcp` in `~/.local/bin`; use that as `command`, without `args`, if you have no Node.js.

If the server needs a token, add `T3PT_TOKEN` to `env`.

It lists 21 tools, enough to set up a project, run tests, answer questions, and read findings, the release gate and the report. Every input and output is described. To list the administration tools as well (agents, schedules, settings, prompts and others), add `"args": ["--profile", "full"]`. To hide every tool that changes something, set `T3PT_MCP_READ_ONLY` to `1` in `env`.

It is listed in the [MCP Registry](https://registry.modelcontextprotocol.io/v0/servers?search=io.github.t3ratech/t3rnel-power-testing) as `io.github.t3ratech/t3rnel-power-testing`, and on Glama, where you can browse its tools and quality score:

[![T3rnel Power Testing on Glama](https://glama.ai/mcp/servers/t3ratech/t3rnel-power-testing/badges/score.svg)](https://glama.ai/mcp/servers/t3ratech/t3rnel-power-testing)

## Architecture highlights

- **Agents reason; Rust asserts.** Models plan exploration and judge ambiguous UX/copy issues while deterministic Rust enforces budgets, scope gates, network checks, accessibility/security checks, and scoring.
- **PostgreSQL-backed durability.** All state, observations, hash-chained event ledgers, findings, and prompts live in PostgreSQL (standard Postgres 16+ or Neon).
- **Credential vault and tamper-evident logs.** Credentials in the write-only vault use Argon2id/HKDF-SHA512 key derivation and XChaCha20-Poly1305 AEAD envelope encryption backed by an explicit master key (OS keyring, `0600` key file, or `T3PT_VAULT_MASTER_KEY`). Scope attestations are signed with HMAC-SHA512 and event logs are SHA-512 hash-chained.
- **Rust backend + thin React console.** All orchestration, A2A dispatch, gateway policy, drivers, scanners, and storage run in native Rust (`crates/` and `bins/`). Node.js is used for the Vite/React console (`console/`) and external MCP browser bridges.
- **22 specialised agent roles & A2A.** Exposed over versioned REST/SSE (`/api/v1/*`) and per-role JSON-RPC 2.0 endpoints (`/a2a/<role>/`).

## Build from source

Prerequisites: Rust (stable), PostgreSQL 16+, and Node 20+ (for the console UI and MCP browser bridges).

```bash
cp .env.example .env
# Set DATABASE_URL and either configure T3PT_VAULT_KEY_FILE (~/.t3pt/vault.key, mode 0600)
# or T3PT_VAULT_MASTER_KEY, plus a strong T3PT_API_TOKEN (or T3PT_LOCAL_ONLY=1 while it listens only on 127.0.0.1).

# 1. Start the Rust API, A2A routers, and embedded task worker
cargo run -p t3pt-server

# 2. In another terminal, start the React console on http://127.0.0.1:3000
npm install
npm run dev
```

Verify the workspace build and tests:

```bash
cargo check --workspace
cargo test --workspace
```

Use the CLI client or MCP server:

```bash
cargo run -p t3pt -- health
cargo run -p t3pt -- probes
cargo run -p t3pt-mcp
```

## Documentation

- [User guide](docs/user-guide.md)
- [Scan your code on your own machine or in your pipeline](docs/scan-your-code.md)
- [Configuration and CLI reference](docs/cli-reference.md)
- [Architecture overview](docs/architecture.md)
- [Bug Zoo benchmark: test a model or a tool](benchmarks/README.md)
- [Contributing](CONTRIBUTING.md)
- [Security policy](SECURITY.md)

## Responsible use

Only run active testing, security sweeps, and fuzzing against systems you own or are explicitly authorised to test. Scope registration, ownership verification, and action-class gates block unverified targets and adversarial actions on production surfaces.

## Licence

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) and [ACKNOWLEDGEMENTS.md](ACKNOWLEDGEMENTS.md).
