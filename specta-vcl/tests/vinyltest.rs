//! Runs the generated VCL in Vinyl Cache and checks each URL it hands on.
//!
//! Set `SPECTA_VINYL_TREE` to a built `vinyl-cache` source tree. For the VCL
//! with sorting off and then on, the test writes it and a `.vtc` file that
//! sends a corpus of URLs through it, then runs the tree's `vinyltest` twice,
//! the second time with the PCRE2 JIT off. Without the variable the test
//! reports that it skipped.

#[path = "support/cases.rs"]
mod cases;

use std::{
    cmp::Ordering,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, Errors, HOST};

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

/// Whether `std.querysort` may order two different parameters of `url`
/// either way, which `qsort` leaves to the platform.
fn has_ties(url: &str) -> bool {
    let Some((_, query)) = url.split_once('?') else {
        return false;
    };
    let params: Vec<&str> = query.split('&').filter(|param| !param.is_empty()).collect();
    params.iter().enumerate().any(|(index, a)| {
        params
            .iter()
            .skip(index + 1)
            .any(|b| a != b && cases::compare_params(a, b) == Ordering::Equal)
    })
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

fn vtc(vcl_path: &Path, corpus: &[(usize, String)], sort: bool) -> Result<String, String> {
    // With sorting on, the generated file imports std, and importing it here
    // as well must be accepted.
    let import = if sort { "\timport std;\n" } else { "" };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "vtest \"specta-vcl differential, sort {sort}\"\n\n\
         vinyl v1 -vcl {{\n\
         {import}\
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

    let errors = if sort { Errors::Kind } else { Errors::Exact };
    for (position, (index, url)) in corpus.iter().enumerate() {
        let case = CASES
            .get(*index)
            .ok_or_else(|| format!("no case {index}"))?;
        let expected = cases::expected(case, url, 4096, sort);
        if sort && has_ties(&expected) {
            continue;
        }
        cases::same_origin(case, url, &expected, errors)
            .map_err(|error| format!("corpus URL {url} breaks the invariant: {error}"))?;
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

    // Headers that nearly fill the request size limit leave the URL copies,
    // and querysort's pointer per parameter, room in the workspace. Each
    // header stays under `http_req_hdr_len`.
    if let Some(case) = CASES.first() {
        let filler = "b".repeat(6_500);
        let headers: String = (1..=4)
            .map(|n| format!(" -hdr \"x-big-{n}: {filler}\""))
            .collect();
        let mut long = format!("{}?cursor=x&utm_source=", case.path);
        long.push_str(&"j".repeat(4096_usize.saturating_sub(long.len())));
        let many = format!("{}?{}", case.path, "limit=1&".repeat(500));
        for url in [long, many] {
            let expected = cases::expected(case, &url, 4096, sort);
            let _ = writeln!(
                out,
                "\ttxreq -url \"{url}\" -hdr \"Host: {HOST}\"{headers}\n\trxresp\n\texpect resp.status == 200\n\texpect resp.body == \"{expected}\""
            );
        }
    }
    out.push_str("} -run\n");
    Ok(out)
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
    let corpus = corpus();
    for sort in [false, true] {
        let vcl_path = dir.join(format!("specta-sort-{sort}.vcl"));
        fs::write(&vcl_path, cases::vcl(sort)).expect("the VCL is written");
        let vtc = vtc(&vcl_path, &corpus, sort).expect("the corpus keeps the invariant");
        let vtc_path = dir.join(format!("differential-sort-{sort}.vtc"));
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
}
