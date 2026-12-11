//! du — estimate file space usage.
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;

/// Total size of path in bytes (files: len, dirs: recursive sum).
pub fn disk_usage(path: &str) -> std::io::Result<u64> {
    let p = Path::new(path);
    let md = fs::symlink_metadata(p)?;
    if md.is_dir() {
        let mut total = 0u64;
        for entry in fs::read_dir(p)? {
            let e = entry?;
            total += disk_usage(&e.path().to_string_lossy())?;
        }
        Ok(total)
    } else {
        Ok(md.len())
    }
}

/// Human-readable size.
pub fn human(n: u64) -> String {
    const U: [&str; 5] = ["", "K", "M", "G", "T"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n}")
    } else {
        format!("{v:.1}{}", U[i])
    }
}
