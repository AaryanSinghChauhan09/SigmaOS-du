# AGENTS.md — SigmaOS-du

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Rules

- No unsafe code (`#![forbid(unsafe_code)]`).
- No hardcoded secrets — env vars or secret manager only.
- GPL-3.0-or-later. SigmaOS identity only; no upstream project references.
- Single `main` branch; tests follow AAA pattern.
- Component manifest: `COMPONENT.toml`. Interconnect: `tools-sigmaos.sh`.
- NO DEMO & NO STUB — real working code only.
- Fidelity target: byte-identical observable behaviour vs the reference
  tool where applicable.

## Debian / Mint Track (Stability & Packaging)

- [ ] Signed `.deb` publish into `trixie-sigmaos` via
  `SigmaOS-pkgs-deb/scripts/publish-deb.sh`
- [ ] Installed-system verification on clean trixie: `apt install
  sigmaos-du`
- [ ] du output byte-identical to Debian `coreutils` du on trixie

Maintenance & R&D (Debian-like stability):

- Track Debian `coreutils` stable releases and backport safe du
  semantics compatible with SigmaOS identity.
- Maintain a compatibility matrix: every du flag vs. Debian reference
  behavior.
- Regression watch: run du differential tests on every Debian point
  release in CI; record results in `wiki/Regression-matrix.md`.

## Component notes

- du(1)-compatible disk usage reporter

## Repository Skill

- Read `.agents/skills/sigmaos-du-maintenance/SKILL.md` before changing code, tests, manifests, or documentation.
- Also load `~/.agents/skills/sigmaos-universal-component-maintenance/SKILL.md` (universal rules for all SigmaOS repos).
- Also load `~/.agents/skills/sigmaos-engineering-principles-extended/SKILL.md` (domain-specific rules).
- Also load `.agents/skills/sigmaos-debian-mint-parity/SKILL.md`, `.agents/skills/sigmaos-testing-and-verification/SKILL.md`, and `.agents/skills/sigmaos-docs-wiki-and-security/SKILL.md`.
