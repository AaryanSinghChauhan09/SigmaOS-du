use sigmaos_du::{human, parse_block_size, run, DuOptions, SizeMode};
use std::fs;

fn setup(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sigdu-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub/deep")).unwrap();
    fs::write(dir.join("a"), b"12345").unwrap();
    fs::write(dir.join("sub/deep/f"), b"xy").unwrap();
    dir
}

#[test]
fn summarizes_directory() {
    let dir = setup("sum");
    let opts = DuOptions {
        summarize: true,
        ..Default::default()
    };
    let (out, code) = run(&[dir.to_string_lossy().into_owned()], &opts);
    assert_eq!(code, 0);
    assert!(out.ends_with(&format!("\t{}\n", dir.display())));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn apparent_size_uses_file_lengths() {
    let dir = setup("app");
    let opts = DuOptions {
        mode: SizeMode::Apparent,
        block_size: 1,
        ..Default::default()
    };
    let (out, _) = run(&[dir.join("a").to_string_lossy().into_owned()], &opts);
    assert!(out.starts_with("5\t"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dedups_repeated_arguments() {
    let dir = setup("dedup");
    let p = dir.to_string_lossy().into_owned();
    let opts = DuOptions {
        summarize: true,
        ..Default::default()
    };
    let (out, _) = run(&[p.clone(), p], &opts);
    // second identical arg is skipped entirely
    assert_eq!(out.lines().count(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn human_formats() {
    assert_eq!(human(0), "0");
    assert_eq!(human(512), "512");
    assert_eq!(human(4096), "4.0K");
    assert_eq!(human(20480), "20K");
}

#[test]
fn parses_block_sizes() {
    assert_eq!(parse_block_size("1K"), Some(1024));
    assert_eq!(parse_block_size("1M"), Some(1024 * 1024));
    assert_eq!(parse_block_size("512"), Some(512));
    assert_eq!(parse_block_size("1KB"), Some(1000));
    assert_eq!(parse_block_size("bogus"), None);
}
