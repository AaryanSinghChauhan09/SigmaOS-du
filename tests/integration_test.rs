// SPDX-License-Identifier: GPL-3.0-or-later
//! Integration tests for sigmaos-du (binary-level, AAA pattern).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_du");

fn setup(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sigdu-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub/deep")).unwrap();
    fs::write(dir.join("a"), b"12345").unwrap();
    fs::write(dir.join("sub/deep/f"), b"xy").unwrap();
    dir
}

fn du(dir: &PathBuf, args: &[&str]) -> (String, i32) {
    let out = Command::new(BIN)
        .args(args)
        .arg(dir)
        .output()
        .expect("execute failed");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

#[test]
fn summarizes_directory() {
    // Arrange
    let dir = setup("sum");

    // Act
    let (out, code) = du(&dir, &["-s"]);

    // Assert
    assert_eq!(code, 0);
    let line = out.trim();
    let (blocks, path) = line.split_once('\t').expect("tab-separated output");
    assert!(blocks.parse::<u64>().unwrap() > 0);
    assert!(path.ends_with("sigdu-") || !path.is_empty());
}

#[test]
fn all_flag_lists_files() {
    // Arrange
    let dir = setup("all");

    // Act
    let (out, code) = du(&dir, &["-a"]);

    // Assert
    assert_eq!(code, 0);
    assert!(out.contains("/a"));
    assert!(out.contains("/sub/deep/f"));
}

#[test]
fn summarize_hides_children() {
    // Arrange
    let dir = setup("sumhide");

    // Act
    let (out, _) = du(&dir, &["-s"]);

    // Assert — only the total line, no per-file entries
    assert_eq!(out.lines().count(), 1);
}

#[test]
fn human_readable_block_size() {
    // Arrange
    let dir = setup("human");

    // Act
    let (out, code) = du(&dir, &["-sh"]);

    // Assert
    assert_eq!(code, 0);
    let size = out.split('\t').next().unwrap_or("");
    assert!(
        size.ends_with('K') || size.ends_with('M') || size.ends_with('G'),
        "unexpected human-readable size: {size:?}"
    );
}

#[test]
fn missing_operand_fails() {
    // Act
    let out = Command::new(BIN)
        .arg("/nonexistent-sigdu-path")
        .output()
        .expect("execute failed");

    // Assert
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("cannot access"));
}

#[test]
fn exclude_pattern_skips_matches() {
    // Arrange
    let dir = setup("excl");

    // Act
    let (out, code) = du(&dir, &["-a", "--exclude=a"]);

    // Assert
    assert_eq!(code, 0);
    assert!(!out.lines().any(|l| l.ends_with("/a")));
}
