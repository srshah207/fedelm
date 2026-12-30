//! WHAT: Guard test asserting zero forbidden derivative brand strings in public-facing docs/SVGs.
//! WHY:  Keeps Fedelm's brand voice original and independent across README, launch copy, and SVGs.
//! FLOW: Read `README.md`, `docs/GITHUB-LAUNCH-KIT.md`, `assets/**/*.svg` -> Case-insensitive checks.

use std::fs;
use std::path::{Path, PathBuf};

fn collect_svgs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_svgs(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        {
            out.push(path);
        }
    }
}

fn contains_word_ci(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let target = word.as_bytes();
    let lower_hay: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    let lower_tgt: Vec<u8> = target.iter().map(u8::to_ascii_lowercase).collect();
    let mut start = 0;
    while let Some(pos) = lower_hay[start..]
        .windows(lower_tgt.len())
        .position(|w| w == lower_tgt.as_slice())
    {
        let idx = start + pos;
        let end = idx + lower_tgt.len();
        let left_ok = idx == 0 || !lower_hay[idx - 1].is_ascii_alphanumeric();
        let right_ok = end == lower_hay.len() || !lower_hay[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

#[test]
fn public_docs_and_svgs_contain_no_forbidden_derivative_brand_strings() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let mut targets = vec![
        root.join("README.md"),
        root.join("docs").join("GITHUB-LAUNCH-KIT.md"),
    ];
    collect_svgs(&root.join("assets"), &mut targets);

    let phrases = [
        "apple-native",
        "apple-style",
        "macos-style",
        "finder-style",
        "apple dark",
        "apple light",
    ];
    let words = ["idm", "spotlight"];

    let mut violations = Vec::new();
    for path in targets {
        let content = fs::read_to_string(&path).expect("readable public file");
        let lower = content.to_ascii_lowercase();
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for p in phrases {
            if lower.contains(p) {
                violations.push(format!("{rel}: contains '{p}'"));
            }
        }
        for w in words {
            if contains_word_ci(&content, w) {
                violations.push(format!("{rel}: contains word '{w}'"));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "forbidden derivative brand strings found:\n{}",
        violations.join("\n")
    );
}
