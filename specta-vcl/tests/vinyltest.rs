//! Runs the generated VCL in Vinyl Cache and checks each URL it hands on.
//!
//! Set `SPECTA_VINYL_TREE` to a built `vinyl-cache` source tree. The test
//! writes the generated VCL and a `.vtc` file that sends a corpus of URLs
//! through it, then runs the tree's `vinyltest` twice, the second time with
//! the PCRE2 JIT off. Without the variable the test reports that it skipped.

#[path = "support/cases.rs"]
mod cases;

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, HOST};

const SEED: [u8; 32] = *b"specta-vcl in vinyld, same seed!";
const SAMPLES: usize = 1500;

/// The URLs to send, as `(case index, url)`.
fn corpus() -> Vec<(usize, String)> {
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &SEED),
    );
    let strategy = cases::urls();
    let mut urls = Vec::with_capacity(SAMPLES + 8);
    while urls.len() < SAMPLES {
        let (index, url) = strategy
            .new_tree(&mut runner)
            .expect("the strategy yields URLs")
            .current();
        // A request line cannot hold a space or a control character.
        if url.bytes().all(|byte| byte > b' ' && byte != 0x7f) {
            urls.push((index, url));
        }
    }

    // URLs around the 4096-byte bound.
    if let Some(case) = CASES.first() {
        for len in [4095_usize, 4096, 4097] {
            let mut url = format!("{}?cursor=x&utm_source=", case.path);
            url.push_str(&"j".repeat(len.saturating_sub(url.len())));
            urls.push((0, url));
        }
    }
    urls
}

/// `text` as a VTC string body: `"` and `\` escaped, `$` hidden from macro
/// expansion, and every byte outside printable ASCII written as `\xHH`.
fn vtc_string(text: &str) -> String {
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

fn vtc(vcl_path: &Path, corpus: &[(usize, String)]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "vtest \"specta-vcl differential\"\n\n\
         vinyl v1 -vcl {{\n\
         \tbackend default none;\n\
         \tinclude \"{}\";\n\
         \tsub vcl_recv {{\n\
         \t\tcall specta_recv;\n\
         \t\treturn (synth(200));\n\
         \t}}\n\
         \tsub vcl_synth {{\n\
         \t\tset resp.http.x-url = req.url;\n\
         \t\tset resp.body = req.url;\n\
         \t\treturn (deliver);\n\
         \t}}\n\
         }} -start\n\n\
         client c1 {{",
        vcl_path.display()
    );

    for (position, (index, url)) in corpus.iter().enumerate() {
        let case = CASES.get(*index).expect("the corpus names a case");
        let expected = cases::expected(case, url, 4096);
        if let Err(error) = cases::same_origin(case, url, &expected) {
            out.clear();
            let _ = write!(out, "corpus URL {url} breaks the invariant: {error}");
            return out;
        }
        let (url, expected) = (vtc_string(url), vtc_string(&expected));
        let _ = writeln!(
            out,
            "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.body == \"{expected}\""
        );
        // HEAD shares GET's filtering, and every other method is left alone.
        if position % 10 == 0 && expected.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
            let _ = writeln!(
                out,
                "\ttxreq -req HEAD -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp -no_obj\n\texpect resp.http.x-url == \"{expected}\"\n\
                 \ttxreq -req POST -url \"{url}\" -hdr \"Host: {HOST}\"\n\trxresp\n\texpect resp.body == \"{url}\""
            );
        }
    }

    // Headers that nearly fill the request size limit leave the two URL
    // copies room in the workspace. Each stays under `http_req_hdr_len`.
    if let Some(case) = CASES.first() {
        let mut url = format!("{}?cursor=x&utm_source=", case.path);
        url.push_str(&"j".repeat(4096_usize.saturating_sub(url.len())));
        let expected = format!("{}?cursor=x", case.path);
        let filler = "b".repeat(6_500);
        let headers: String = (1..=4)
            .map(|n| format!(" -hdr \"x-big-{n}: {filler}\""))
            .collect();
        let _ = writeln!(
            out,
            "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"{headers}\n\trxresp\n\texpect resp.status == 200\n\texpect resp.body == \"{expected}\""
        );
    }
    out.push_str("} -run\n");
    out
}

#[test]
fn vinyld_hands_on_the_urls_the_spec_expects() {
    let Some(tree) = std::env::var_os("SPECTA_VINYL_TREE").map(PathBuf::from) else {
        eprintln!("skipped: set SPECTA_VINYL_TREE to a built vinyl-cache tree to run this test");
        return;
    };
    let vinyltest = tree.join("bin").join("vinyltest").join("vinyltest");
    assert!(
        vinyltest.exists(),
        "SPECTA_VINYL_TREE has no {}",
        vinyltest.display()
    );

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("specta-vcl-vinyltest");
    fs::create_dir_all(&dir).expect("the scratch directory exists");
    let vcl_path = dir.join("specta.vcl");
    fs::write(&vcl_path, cases::vcl()).expect("the VCL is written");
    let vtc = vtc(&vcl_path, &corpus());
    assert!(vtc.starts_with("vtest"), "{vtc}");
    let vtc_path = dir.join("differential.vtc");
    fs::write(&vtc_path, &vtc).expect("the VTC is written");

    for params in [&[][..], &["-p", "pcre2_jit_compilation=off"][..]] {
        // The corpus logs more than vinyltest's default 1M log buffer holds.
        let output = Command::new(&vinyltest)
            .args(["-i", "-q", "-b", "64M"])
            .args(params)
            .arg(&vtc_path)
            .current_dir(&tree)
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
