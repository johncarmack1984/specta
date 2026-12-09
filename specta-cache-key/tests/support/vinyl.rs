//! Running VTC files with a vinyl-cache tree's vinyltest.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Command,
};

/// `text` as a VTC string body: `"` and `\` escaped, `$` hidden from macro
/// expansion, and every byte outside printable ASCII written as `\xHH`.
pub fn vtc_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'$' => out.push_str("\\x24"),
            0x21..=0x7e => out.push(char::from(byte)),
            _ => {
                let _ = write!(out, "\\x{byte:02x}");
            }
        }
    }
    out
}

/// Runs `vtc_path` with the tree's vinyltest, with the PCRE2 JIT on and off.
pub fn run_vinyltest(tree: &Path, vtc_path: &Path) {
    let vinyltest = tree.join("bin").join("vinyltest").join("vinyltest");
    assert!(
        vinyltest.exists(),
        "SPECTA_VINYL_TREE has no {}",
        vinyltest.display()
    );
    for params in [&[][..], &["-p", "pcre2_jit_compilation=off"][..]] {
        // The corpus logs more than vinyltest's default 1M log buffer holds.
        let output = Command::new(&vinyltest)
            .args(["-i", "-q", "-b", "64M"])
            .args(params)
            .arg(vtc_path)
            .current_dir(tree)
            .output()
            .expect("vinyltest runs");
        assert!(
            output.status.success(),
            "vinyltest {params:?} failed on {}:\n{}{}",
            vtc_path.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// The vinyl-cache tree to test against, if `SPECTA_VINYL_TREE` names one.
pub fn tree() -> Option<PathBuf> {
    let tree = std::env::var_os("SPECTA_VINYL_TREE").map(PathBuf::from);
    if tree.is_none() {
        eprintln!("skipped: set SPECTA_VINYL_TREE to a built vinyl-cache tree to run this test");
    }
    tree
}
