# SigmaOS-du — Current Working & Connection Status

> **Last Inspected:** 2026-12-26

## Component

- **Name:** SigmaOS-du
- **Description:** du(1)-compatible disk usage reporter
- **Manifest:** `COMPONENT.toml`
- **Agent rules:** `AGENTS.md`

## Working status

- Implementation: Rust crate, real working code — no stubs.
- Verification gates: `cargo build`, `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`.
- Tests: AAA-pattern integration tests under `tests/`.

## Contract

- Provides: `du`
- Depends on: (none)
- Interconnect hook: `tools-sigmaos.sh`

## Maturity

- **Status:** Implemented
- **Test evidence:** `cargo test`
- **Next milestone:** Maintained

## Connection status

- Part of the SigmaOS multi-repository component ecosystem; single `main` branch per repository.

## AI agent rules for future development

See `AGENTS.md` — it is the authoritative rule set.

## Maintenance & R&D (Debian-like stability)

- Track Debian `coreutils` stable releases and backport safe du semantics.
- Maintain a compatibility matrix: every du flag vs. Debian reference behavior.
- Regression watch: run du differential tests on every Debian point release in CI.
