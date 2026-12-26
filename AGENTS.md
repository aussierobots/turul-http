# Repository Guidelines

The rules for this repository are in [CLAUDE.md](CLAUDE.md). It is the single source, so this file does not restate them: read it before changing code, ADRs or workspace configuration.

- Governing design: [ADR-001](docs/adr/ADR-001-http-streaming-contract.md), [ADR-002](docs/adr/ADR-002-public-surface-and-backend-selection.md), [ADR-003](docs/adr/ADR-003-browser-and-wasi-host-adapters.md) and [ADR-005](docs/adr/ADR-005-admission-limits.md). Read them before changing structure.
- HTTP is protocol-neutral and execution-provider-independent; frameworks classify work at dispatch (ADR-001 D12).
- Verification: `scripts/check-changed.sh` while working; the full gates (`scripts/check-pinned.sh`) at an integration and before parking. [CLAUDE.md](CLAUDE.md), Verification, says which is due.
