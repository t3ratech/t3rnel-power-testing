# Architecture Overview

T3rnel Power Testing separates probabilistic reasoning from deterministic verification across clean crate boundaries.

## Workspace Layout

- **Core (`t3rnel-power-testing-core`)**: Typed identifiers, domain models, journey AST, config loader, SHA-512 hash-chaining, Argon2id/HKDF-SHA512 + XChaCha20-Poly1305 vault primitives, HMAC-SHA512 scope attestations, and offline signed entitlements.
- **Storage & Bus (`store`, `bus`)**: PostgreSQL migrations, pooled/unpooled runtime selection, encrypted secrets vault, append-only SHA-512 hash-chained run ledger, and live tokio broadcast bus.
- **Control & Execution (`conductor`, `agent`, `a2a`, `journey`)**: Dual-engine conductor supporting autonomous exploration, claim-driven verification, 22 specialised agent roles, versioned prompt governance, and A2A JSON-RPC 2.0 endpoints (`/a2a/<role>/`).
- **Policy & Drivers (`gateway`, `drivers`, `checks`, `interposer`)**: Default-deny SSRF/environment/action-class policy enforcement, secret redaction before model prompts, Playwright MCP, CDP, Flutter Web semantics bridge, ADB/Artemis mobile drivers, HTTP interposer proxy, and 18 containerized scanner adapters with SARIF 2.1.0 ingestion.
- **Verification & Reporting (`codegen`, `scoring`, `bugzoo`, `knowledge`)**: Multi-framework test emission, confined mutant sabotage checking, source-grounded patch suggestions, release gate evaluation, multi-surface calibration benchmark, and Markdown knowledge packs.
- **Transport Surfaces (`api`, `t3pt-server`, `t3pt-worker`, `t3pt`, `t3pt-mcp`, `t3pt-plugin`)**: Versioned `/api/v1/*` REST/SSE control plane with OpenAPI and Prometheus `/metrics`, standalone CLI, stdio MCP bridge, and host plugin runtime.
