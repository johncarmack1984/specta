//! Runs the generated Fastly VCL in falco, which models Fastly's VCL with the
//! same PCRE2 the Vinyl test uses, and checks each URL it hands on.
//!
//! Set `SPECTA_FALCO` to a falco binary. The test writes the generated VCL,
//! a `vcl_recv` that calls it, and a falco test per URL of a seeded corpus,
//! then runs `falco test`. Without the variable the test reports that it
//! skipped.

#[path = "support/cases.rs"]
mod cases;

use std::{fmt::Write as _, fs, path::PathBuf, process::Command};

use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, HOST};
use specta_vcl::Dialect;

const SEED: [u8; 32] = *b"specta-vcl in falco, same seed!!";
const SAMPLES: usize = 1500;

/// The URLs to run, as `(case index, url)`. A Fastly long string ends at
/// `"}`, so no URL holds that. No URL holds `#` either: falco rebuilds
/// `req.url` from Go's `url.URL` and reads its `RawFragment`, which Go leaves
/// empty for most fragments, so setting a URL with one drops it before the
/// generated VCL runs. The interpreter and vinyld tests cover `#`.
fn corpus() -> Vec<(usize, String)> {
    let mut runner = TestRunner::new_with_rng(
        Config::default(),
        TestRng::from_seed(RngAlgorithm::ChaCha, &SEED),
    );
    let strategy = cases::urls();
    let mut urls = Vec::with_capacity(SAMPLES);
    while urls.len() < SAMPLES {
        let (index, url) = strategy
            .new_tree(&mut runner)
            .expect("the strategy yields URLs")
            .current();
        if !url.contains("\"}") && !url.contains('#') {
            urls.push((index, url));
        }
    }
    urls
}

/// The falco tests: one per URL, each setting the method and URL, calling
/// `vcl_recv`, and checking the URL it leaves.
fn tests(corpus: &[(usize, String)]) -> Result<String, String> {
    let mut out = String::new();
    for (position, (index, url)) in corpus.iter().enumerate() {
        let case = CASES
            .get(*index)
            .ok_or_else(|| format!("no case {index}"))?;
        let method = match position % 10 {
            3 => "HEAD",
            7 => "POST",
            _ => "GET",
        };
        let expected = if method == "POST" {
            url.clone()
        } else {
            cases::expected(case, url, 4096, false)
        };
        cases::same_origin(case, url, &expected, false)
            .map_err(|error| format!("corpus URL {url} breaks the invariant: {error}"))?;
        let _ = writeln!(
            out,
            "// @scope: recv\n\
             sub test_url_{position} {{\n\
             \x20 testing.override_host(\"{HOST}\");\n\
             \x20 set req.method = \"{method}\";\n\
             \x20 set req.url = {{\"{url}\"}};\n\
             \x20 testing.call_subroutine(\"vcl_recv\");\n\
             \x20 assert.equal(req.url, {{\"{expected}\"}});\n\
             }}\n"
        );
    }
    Ok(out)
}

#[test]
fn falco_hands_on_the_urls_the_spec_expects() {
    let Some(falco) = std::env::var_os("SPECTA_FALCO").map(PathBuf::from) else {
        eprintln!("skipped: set SPECTA_FALCO to a falco binary to run this test");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("specta-vcl-falco");
    fs::create_dir_all(&dir).expect("the scratch directory exists");

    let main = format!(
        "{}\nsub vcl_recv {{\n  #FASTLY recv\n  call specta_recv;\n  return (pass);\n}}\n",
        cases::vcl(false, Dialect::Fastly)
    );
    let main_path = dir.join("main.vcl");
    fs::write(&main_path, main).expect("the VCL is written");
    let tests = tests(&corpus()).expect("the corpus names known cases");
    fs::write(dir.join("main.test.vcl"), tests).expect("the tests are written");

    let output = Command::new(&falco)
        .arg("test")
        .arg("-I")
        .arg(&dir)
        .arg(&main_path)
        .output()
        .expect("falco runs");
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "falco test failed on {}:\n{report}",
        main_path.display()
    );
    assert!(
        report.contains(&format!("{SAMPLES} passed, 0 failed")),
        "falco did not pass every test:\n{report}"
    );
}
