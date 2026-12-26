# SigmaOS-du — Regression Matrix

Regression watch results for Debian point-release compatibility testing.

## Purpose

Track `sigmaos-du` output compatibility with Debian `coreutils` du across
Debian point releases.

## Test Matrix

| Debian Point Release | Flags Tested | Output Units | Byte-Identical | Status | CI Run |
|---|---|---|---|---|---|
| trixie 13.1 | -a, -c, -s, -h | bytes, human | pending | — | — |
| trixie 13.2 | --apparent-size, -k, -m | kilo, mega | pending | — | — |
| trixie 13.3 | -B, -x, -L, --max-depth | block, one-fs | pending | — | — |

## Validation Categories

| Category | Description | Example Flag |
|---|---|---|
| basic_du | Default disk usage | (no flags) |
| all_files | Include all files | `-a` |
| total | Grand total | `-c` |
| summarize | Summarize only | `-s` |
| human_readable | Human-readable sizes | `-h` |

## How to Record Results

After each CI run against a Debian point release:

1. Run `cargo test` to verify differential behavior
2. Run du against Debian `coreutils` du and compare output byte-by-byte
3. Add a row to the Test Matrix above
4. Commit and push to `main`

## See Also

- [Home](Home.md) — component overview
- [AGENTS.md](../AGENTS.md) — engineering rules
- [STATUS.md](../STATUS.md) — current state dashboard
