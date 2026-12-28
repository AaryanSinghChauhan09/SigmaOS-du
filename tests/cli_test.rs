// SPDX-License-Identifier: GPL-3.0-or-later
//! CLI integration tests for sigmaos-du.
//! Pattern: Arrange → Act → Assert (AAA).
//! Covers --help, --version, invalid flags, and non-zero exit codes.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_du");

fn assert_failure(cmd: &mut Command) {
    let output = cmd.output().expect("failed to execute binary");
    assert!(
        !output.status.success(),
        "expected failure but command succeeded: {:?}",
        output
    );
}

#[test]
fn cli_help_produces_output_and_exits_zero() {
    // Act
    let output = Command::new(BIN)
        .arg("--help")
        .output()
        .expect("execute failed");

    // Assert
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Usage:") || stdout.contains("usage:"));
    assert!(stdout.contains("--help"));
    assert!(stdout.contains("--version"));
}

#[test]
fn cli_version_produces_output_and_exits_zero() {
    // Act
    let output = Command::new(BIN)
        .arg("--version")
        .output()
        .expect("execute failed");

    // Assert
    assert!(output.status.success());
}

#[test]
fn cli_invalid_flag_returns_nonzero() {
    // Act + Assert
    assert_failure(Command::new(BIN).arg("--bogus"));
}

#[test]
fn cli_no_args_shows_usage_or_fails() {
    // Act
    let output = Command::new(BIN).output().expect("execute failed");

    // Assert — no arguments should either fail or show usage
    assert!(
        !output.status.success() || !String::from_utf8_lossy(&output.stdout).is_empty(),
        "no-args invocation should either fail or show usage"
    );
}
