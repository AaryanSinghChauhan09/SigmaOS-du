use sigmaos_du::disk_usage;
use std::fs;

#[test]
fn sums_files() {
    let dir = std::env::temp_dir().join(format!("sigdu-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a"), b"12345").unwrap();
    fs::write(dir.join("b"), b"123").unwrap();
    let total = disk_usage(dir.to_str().unwrap()).unwrap();
    assert!(total >= 8);
    let _ = fs::remove_dir_all(&dir);
}
