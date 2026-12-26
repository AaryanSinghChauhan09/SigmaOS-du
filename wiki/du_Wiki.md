# SigmaOS-du Component Wiki

du(1)-compatible disk usage reporter

## Overview

SigmaOS-du is a SigmaOS component. **Language:** rust · **Tier:** 2 · **Stability:** stable

**Provides:** `du`

**Depends on:** (none)

**License:** GPL-3.0-or-later · **Maturity:** Implemented

**Test evidence:** `cargo test`

## Engineering principles

SigmaOS components follow fleet-wide rules: single responsibility,
fail-fast errors, secure defaults, SOLID/GRASP, DRY/KISS/YAGNI,
AAA + FIRST testing, SigmaOS identity only, GPL-3.0-or-later, and
`#![forbid(unsafe_code)]` outside kernel/driver modules.

## Development & verification

Run the build/test/lint gates before committing:

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

See `AGENTS.md` and `COMPONENT.toml` for the full contract and agent rules.

## Roadmap

**Next milestone:** Maintained

## Debian / Mint track

- Signed `.deb` publish into `trixie-sigmaos` via `SigmaOS-pkgs-deb`
- Installed-system verification on clean trixie: `apt install sigmaos-du`
- du output byte-identical to Debian `coreutils` du on trixie

## Maintenance & R&D (Debian-like stability)

- Track Debian `coreutils` stable releases and backport safe du semantics.
- Maintain a compatibility matrix: every du flag vs. Debian reference behavior.
- Regression watch: run du differential tests on every Debian point release in CI.

## See Also

- [Home](Home.md)
- [SigmaOS connector](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet registry and hub
