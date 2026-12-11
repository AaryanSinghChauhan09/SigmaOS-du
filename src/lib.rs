//! du — estimate file space usage (GNU-compatible).
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What a directory entry contributes before recursion.
#[derive(Debug, Clone, Copy)]
pub enum SizeMode {
    /// st_blocks * 512 (device usage).
    Disk,
    /// st_size for files, 0 for the directory inode itself.
    Apparent,
}

#[derive(Debug, Clone)]
pub struct DuOptions {
    pub all: bool,
    pub summarize: bool,
    pub total: bool,
    pub human: bool,
    pub max_depth: Option<u64>,
    pub one_file_system: bool,
    pub count_links: bool,
    pub mode: SizeMode,
    /// Output block size in bytes (default 1024).
    pub block_size: u64,
}

impl Default for DuOptions {
    fn default() -> Self {
        Self {
            all: false,
            summarize: false,
            total: false,
            human: false,
            max_depth: None,
            one_file_system: false,
            count_links: false,
            mode: SizeMode::Disk,
            block_size: 1024,
        }
    }
}

struct Ctx<'a> {
    opts: &'a DuOptions,
    seen: HashSet<(u64, u64)>,
    out: String,
    errors: u32,
}

fn entry_dev_ino(md: &fs::Metadata) -> (u64, u64) {
    (md.dev(), md.ino())
}

/// Recursively compute usage; append report lines to `ctx.out`.
/// Returns total bytes for this path.
fn walk(ctx: &mut Ctx, path: &Path, is_arg: bool, depth: u64, arg_dev: u64) -> u64 {
    let md = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            ctx.errors += 1;
            eprintln!("du: cannot access '{}': {e}", path.display());
            return 0;
        }
    };
    let is_dir = md.is_dir();

    // GNU du dedups every processed inode (dev,ino): already-counted
    // entries contribute nothing and produce no output.
    if !ctx.opts.count_links && !ctx.seen.insert(entry_dev_ino(&md)) {
        return 0;
    }

    let mut bytes = if is_dir {
        match ctx.opts.mode {
            SizeMode::Disk => md.blocks() * 512,
            SizeMode::Apparent => 0,
        }
    } else {
        match ctx.opts.mode {
            SizeMode::Disk => md.blocks() * 512,
            SizeMode::Apparent => md.len(),
        }
    };

    if is_dir {
        let mut children = match fs::read_dir(path) {
            Ok(rd) => rd,
            Err(e) => {
                ctx.errors += 1;
                eprintln!("du: cannot read directory '{}': {e}", path.display());
                // still print this directory's own total below
                print_dir_line(ctx, path, bytes, is_arg, depth);
                return bytes;
            }
        };
        // Collect entries first so readdir order is preserved.
        let mut entries: Vec<PathBuf> = Vec::new();
        loop {
            match children.next() {
                Some(Ok(e)) => entries.push(e.path()),
                Some(Err(e)) => {
                    ctx.errors += 1;
                    eprintln!("du: error reading '{}': {e}", path.display());
                }
                None => break,
            }
        }
        for child in entries {
            // -x: do not cross filesystem boundaries (relative to the arg's dev).
            if ctx.opts.one_file_system {
                if let Ok(cmd) = fs::symlink_metadata(&child) {
                    if cmd.is_dir() && cmd.dev() != arg_dev {
                        continue;
                    }
                }
            }
            bytes += walk(ctx, &child, false, depth + 1, arg_dev);
        }
        print_dir_line(ctx, path, bytes, is_arg, depth);
    } else if is_arg || (ctx.opts.all && !ctx.opts.summarize) {
        ctx.out.push_str(&format!(
            "{}\t{}\n",
            format_size(bytes, ctx.opts),
            path.display()
        ));
    }
    bytes
}

fn print_dir_line(ctx: &mut Ctx, path: &Path, bytes: u64, is_arg: bool, depth: u64) {
    if ctx.opts.summarize && !is_arg {
        return;
    }
    if let Some(max) = ctx.opts.max_depth {
        if depth > max {
            return;
        }
    }
    ctx.out.push_str(&format!(
        "{}\t{}\n",
        format_size(bytes, ctx.opts),
        path.display()
    ));
}

/// Format byte count in the configured output units (ceiling division).
pub fn format_size(bytes: u64, opts: &DuOptions) -> String {
    if opts.human {
        return human(bytes);
    }
    let bs = opts.block_size.max(1);
    let units = bytes.div_ceil(bs);
    units.to_string()
}

/// GNU `-h` style: 1 decimal, ceiling, K/M/G/T/P/E suffixes.
pub fn human(n: u64) -> String {
    if n < 1024 {
        return n.to_string();
    }
    const U: [&str; 7] = ["", "K", "M", "G", "T", "P", "E"];
    let mut v = n as f64;
    let mut i = 0usize;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    // GNU human-readable: one decimal below 10, integer at/above 10,
    // always rounding upward.
    let shown = if v < 10.0 {
        (v * 10.0).ceil() / 10.0
    } else {
        v.ceil()
    };
    if shown < 10.0 {
        format!("{shown:.1}{}", U[i])
    } else {
        format!("{shown:.0}{}", U[i])
    }
}

/// Run du over `paths`; returns (output, exit_code).
pub fn run(paths: &[String], opts: &DuOptions) -> (String, i32) {
    let mut ctx = Ctx {
        opts,
        seen: HashSet::new(),
        out: String::new(),
        errors: 0,
    };
    let mut grand = 0u64;
    for p in paths {
        let path = PathBuf::from(p);
        let arg_dev = fs::symlink_metadata(&path).map(|m| m.dev()).unwrap_or(0);
        grand += walk(&mut ctx, &path, true, 0, arg_dev);
    }
    if opts.total {
        ctx.out
            .push_str(&format!("{}\ttotal\n", format_size(grand, opts)));
    }
    let code = if ctx.errors > 0 { 1 } else { 0 };
    (ctx.out, code)
}

/// Parse a `--block-size`/`-B` value like `1K`, `1M`, `512`, `1KB`.
pub fn parse_block_size(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num, suffix) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: u64 = num.parse().ok()?;
    let mult = match suffix {
        "" | "B" => 1,
        "K" | "k" | "KiB" => 1024,
        "KB" => 1000,
        "M" | "MiB" => 1024 * 1024,
        "MB" => 1000 * 1000,
        "G" | "GiB" => 1024 * 1024 * 1024,
        "GB" => 1000 * 1000 * 1000,
        "T" | "TiB" => 1024u64.pow(4),
        "TB" => 1000u64.pow(4),
        "P" | "PiB" => 1024u64.pow(5),
        "PB" => 1000u64.pow(5),
        "E" | "EiB" => 1024u64.pow(6),
        "EB" => 1000u64.pow(6),
        "Z" | "ZiB" => 1024u64.pow(7),
        "ZB" => 1000u64.pow(7),
        "Y" | "YiB" => 1024u64.pow(8),
        "YB" => 1000u64.pow(8),
        _ => return None,
    };
    n.checked_mul(mult)
}
