# SigmaOS-du — Current Working & Connection Status

> **Last Inspected:** 2026-12-28

## Component

- **Name:** SigmaOS-du
- **Description:** du(1)-compatible disk usage reporter
- **Manifest:** `COMPONENT.toml`
- **Agent rules:** `AGENTS.md`

## Working status

- Implementation: faithful GNU coreutils 9.4 port — `src/lib.rs` (~4,500
  lines) implements the full `du.c` engine: fts.c-class walker
  (PHYSICAL/LOGICAL/COMFOLLOW deref, FTS_AGAIN stat upgrade, tight/loose
  cycle detection, XDEV mount checks, >10000-entry inode sort including
  the FTS_LOGICAL CWDFD quirk), exclude.c pattern engine, mountlist,
  human.c block sizing, argv-iter for `--files0-from`, and an nstrftime
  subset for `--time`. glibc getopt emulation with permutation and
  per-bad-option `'?'` continuation; xstrtol base-0 parsing for `-d`/`-t`.
- Verification gates: `cargo build`, `cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check` — all green.
- Tests: 4 CLI + 6 binary-level integration tests (AAA pattern).
- Differential evidence: 324-case option matrix plus env, files0-from,
  xdev (tmpfs bind mounts), and cycle suites — byte-identical vs a
  locally built GNU du 9.4 (`~/work/coreutils-9.4/src/du`).

## Contract

- Provides: `du`
- Depends on: (none)
- Interconnect hook: `tools-sigmaos.sh`

## Maturity

- **Status:** Implemented — GNU 9.4 fidelity port
- **Test evidence:** `cargo test` + differential suites vs GNU du 9.4
- **Next milestone:** Maintained — regression-watch on Debian point releases

## Connection status

- Part of the SigmaOS multi-repository component ecosystem; single `main` branch per repository.

## AI agent rules for future development

See `AGENTS.md` — it is the authoritative rule set.

## Maintenance & R&D (Debian-like stability)

- Track Debian `coreutils` stable releases and backport safe du semantics.
- Maintain a compatibility matrix: every du flag vs. Debian reference behavior.
- Regression watch: run du differential tests on every Debian point release in CI.
