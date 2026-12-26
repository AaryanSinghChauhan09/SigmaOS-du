# SigmaOS-du

du(1)-compatible disk usage reporter

## Overview

`SigmaOS-du` — du(1)-compatible disk usage reporter. It follows the fleet-wide
engineering principles: single responsibility, fail-fast errors, secure
defaults, AAA-tested code, and SigmaOS identity only.

## Component Contract

- **Provides:** `du`
- **Depends on:** (none)
- **Maturity:** Implemented
- **Test evidence:** `cargo test`
- **Next milestone:** Maintained

## CLI Usage

```sh
cargo run --release -- -h /path
```

## Maintenance & R&D (Debian-like stability)

- Track Debian `coreutils` stable releases and backport safe du semantics.
- Maintain a compatibility matrix: every du flag vs. Debian reference behavior.
- Regression watch: run du differential tests on every Debian point release in CI.

## See Also

- [SigmaOS](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet connector and registry
- [wiki/Home.md](wiki/Home.md) — full component documentation
