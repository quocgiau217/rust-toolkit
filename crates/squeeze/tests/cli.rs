//! End-to-end tests that drive the real `squeeze` binary on files.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_squeeze");

/// A fresh, empty per-test directory under the system temp dir.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("squeeze-cli-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Compress then decompress `data` via the CLI using default output names,
/// asserting the restored file is byte-identical.
fn cli_round_trip(name: &str, data: &[u8]) {
    let dir = temp_dir(name);
    let input = dir.join("input.bin");
    fs::write(&input, data).unwrap();

    let status = Command::new(BIN)
        .arg("compress")
        .arg(&input)
        .status()
        .unwrap();
    assert!(status.success(), "compress failed for {name}");
    let huf = dir.join("input.bin.huf");
    assert!(huf.exists(), "default compress output missing for {name}");

    // Remove the original so the default decompress output (strip `.huf`)
    // recreates it from scratch.
    fs::remove_file(&input).unwrap();
    let status = Command::new(BIN)
        .arg("decompress")
        .arg(&huf)
        .status()
        .unwrap();
    assert!(status.success(), "decompress failed for {name}");

    assert_eq!(
        fs::read(&input).unwrap(),
        data,
        "CLI round-trip mismatch for {name}"
    );
    let _ = fs::remove_dir_all(&dir);
}

fn lcg_bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut state = seed;
    (0..n)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}

#[test]
fn cli_empty_file() {
    cli_round_trip("empty", &[]);
}

#[test]
fn cli_one_byte_file() {
    cli_round_trip("one-byte", &[0x7F]);
}

#[test]
fn cli_single_symbol_repeated() {
    cli_round_trip("single-symbol", &vec![b'z'; 12_345]);
}

#[test]
fn cli_all_256_byte_values() {
    let data: Vec<u8> = (0..=255u8).rev().cycle().take(256 * 3 + 17).collect();
    cli_round_trip("all-256", &data);
}

#[test]
fn cli_random_incompressible() {
    cli_round_trip("random", &lcg_bytes(2024, 20_000));
}

#[test]
fn cli_explicit_output_paths() {
    let dir = temp_dir("explicit");
    let input = dir.join("a.txt");
    let packed = dir.join("packed.bin");
    let restored = dir.join("restored.txt");
    let data = b"hello hello hello huffman";
    fs::write(&input, data).unwrap();

    assert!(Command::new(BIN)
        .args(["compress"])
        .arg(&input)
        .arg("-o")
        .arg(&packed)
        .status()
        .unwrap()
        .success());
    assert!(Command::new(BIN)
        .args(["decompress"])
        .arg(&packed)
        .arg("-o")
        .arg(&restored)
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read(&restored).unwrap(), data);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_default_decompress_name_without_huf_suffix() {
    let dir = temp_dir("no-suffix");
    let input = dir.join("data");
    let packed = dir.join("packed.bin");
    fs::write(&input, b"abcabc").unwrap();
    assert!(Command::new(BIN)
        .args(["compress"])
        .arg(&input)
        .arg("-o")
        .arg(&packed)
        .status()
        .unwrap()
        .success());
    assert!(Command::new(BIN)
        .arg("decompress")
        .arg(&packed)
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read(dir.join("packed.bin.out")).unwrap(), b"abcabc");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_rejects_non_huf_file() {
    let dir = temp_dir("bad-magic");
    let bogus = dir.join("bogus.huf");
    fs::write(&bogus, b"this is not a huffman file").unwrap();
    let output = Command::new(BIN)
        .arg("decompress")
        .arg(&bogus)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "decompress must fail on non-HUF1 input"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("HUF1"),
        "error should mention HUF1, got: {stderr}"
    );
    assert!(
        !dir.join("bogus").exists(),
        "no output should be written on error"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_refuses_to_overwrite_its_input() {
    let dir = temp_dir("same-file");
    let file = dir.join("data.txt");
    fs::write(&file, b"keep me intact").unwrap();
    let output = Command::new(BIN)
        .arg("compress")
        .arg(&file)
        .arg("-o")
        .arg(&file)
        .output()
        .unwrap();
    assert!(!output.status.success(), "must refuse in == out");
    assert_eq!(fs::read(&file).unwrap(), b"keep me intact");
    let _ = fs::remove_dir_all(&dir);
}
