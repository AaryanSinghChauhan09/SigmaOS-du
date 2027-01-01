# SigmaOS-du

du(1)-compatible disk usage reporter

**Status:** Implemented · stability `stable` · rust · GPL-3.0-or-later

## Component Contract

- **Provides:** `du`
- **Depends on:** none declared
- **Test evidence:** `cargo test`
- **Next milestone:** Maintained

## Overview

du(1)-compatible disk usage reporter.

## Features

- Faithful port of GNU coreutils 9.4 `du.c`
- `-a/--all`, `-c/--total`, `-s/--summarize`, `-h/--human-readable`
- `--apparent-size`, `-k/--kilobytes`, `-m/--megabytes`, `-B/--block-size`
- `--exclude`, `--exclude-from`, `-x/--one-file-system`, `-L/--dereference`
- Depth-limited output with `--max-depth`
- Deterministic exit codes, `--json` machine-readable output
- Byte-identical differential contract vs reference implementation

## Build & Test

```sh
cargo build
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Quick start

```sh
cargo build --release
cargo run --release -- -h /path
# or install: cargo install --path .
```

## Debian / Mint Track (Stability & Packaging)

- [ ] Signed `.deb` publish into `trixie-sigmaos` via `SigmaOS-pkgs-deb/scripts/publish-deb.sh`
- [ ] Installed-system verification on clean trixie: `apt install sigmaos-du`

## License

GPL-3.0-or-later

## See Also

- [SigmaOS](https://github.com/AaryanSinghChauhan09/SigmaOS) — fleet connector & registry
- [SigmaOS-meta](https://github.com/AaryanSinghChauhan09/SigmaOS-meta) — fleet status & agent guide
- [wiki/Home.md](wiki/Home.md) — full component documentation

## Links

- [Repository](https://github.com/AaryanSinghChauhan09/SigmaOS-du)
- [README](../README.md) · [AGENTS](../AGENTS.md) · [COMPONENT.toml](../COMPONENT.toml)
- [SigmaOS Fleet Registry](https://github.com/AaryanSinghChauhan09/SigmaOS)
- [SigmaOS Documentation](https://github.com/AaryanSinghChauhan09/SigmaOS/wiki)
