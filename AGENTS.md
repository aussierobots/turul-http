# Repository Guidelines

The rules for this repository are in [CLAUDE.md](CLAUDE.md). It is the single source, so this file does not restate them: read it before changing code, ADRs or workspace configuration.

- Governing design: [ADR-001](docs/adr/ADR-001-http-streaming-contract.md) and [ADR-002](docs/adr/ADR-002-public-surface-and-backend-selection.md). Read them before changing structure.
- Verification: `scripts/check-changed.sh` while working; the full gates (`scripts/check-pinned.sh`) at an integration and before parking. [CLAUDE.md](CLAUDE.md), Verification, says which is due.
