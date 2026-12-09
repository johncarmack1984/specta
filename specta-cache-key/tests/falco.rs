//! Runs the generated Fastly VCL in falco, which models Fastly's VCL with the
//! same PCRE2 the Vinyl test uses, and checks each URL it hands on.
//!
//! Set `SPECTA_FALCO` to a falco binary. For the VCL with sorting off and
//! then on, the test writes it, a `vcl_hash` that calls it before the URL
//! goes into the hash, and a falco test per URL of a seeded corpus, then runs
//! `falco test`. Without the variable the test reports that it skipped.

#[path = "support/cases.rs"]
mod cases;

use std::{fmt::Write as _, fs, path::PathBuf, process::Command};

use proptest::{
    strategy::{Strategy, ValueTree},
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, HOST};
use specta_cache_key::Dialect;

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

/// falco's model of `querystring.sort`: keys and values decoded, a repeated
/// key's values grouped under its first occurrence, the parameters sorted by
/// key, and each value written back with Go's `url.QueryEscape`. On a query
/// with no `%` or `+`, the only kind the generated VCL sorts, decoding changes
/// nothing.
fn falco_sort(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let mut items: Vec<(&str, Option<Vec<&str>>)> = Vec::new();
    for segment in query.split('&') {
        match segment.split_once('=') {
            None => items.push((segment, None)),
            Some((key, value)) => match items.iter_mut().find(|(name, _)| *name == key) {
                Some((_, values)) => values.get_or_insert_with(Vec::new).push(value),
                None => items.push((key, Some(vec![value]))),
            },
        }
    }
    items.sort_by(|a, b| a.0.cmp(b.0));
    let params: Vec<String> = items
        .iter()
        .map(|(key, values)| match values {
            None => key.to_string(),
            Some(values) => values
                .iter()
                .map(|value| format!("{key}={}", go_query_escape(value)))
                .collect::<Vec<_>>()
                .join("&"),
        })
        .collect();
    format!("{path}?{}", params.join("&"))
}

/// Go's `url.QueryEscape`: unreserved bytes as they are, a space as `+`, and
/// every other byte as `%XX`.
fn go_query_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// Whether the generated Fastly VCL sorts `filtered`, the URL its filter
/// leaves on `case`: a sortable route, two or more parameters, and no `%` or
/// `+` in the query.
fn sorts(case: &cases::Case, filtered: &str) -> bool {
    let query = filtered.split_once('?').map_or("", |(_, query)| query);
    case.sortable && query.contains('&') && !query.contains(['%', '+'])
}

/// The falco tests, one per URL, each setting the method and URL, calling
/// `vcl_hash`, where the generated subroutine runs, and checking the URL it
/// leaves. With `sort`, a URL whose kept keys repeat is skipped: falco merges
/// a repeated key into its first occurrence, which Fastly documents it doesn't
/// do. Returns the tests and how many there are.
fn tests(corpus: &[(usize, String)], sort: bool) -> Result<(String, usize), String> {
    let mut out = String::new();
    let mut count = 0;
    for (position, (index, url)) in corpus.iter().enumerate() {
        let case = CASES
            .get(*index)
            .ok_or_else(|| format!("no case {index}"))?;
        let method = match position % 10 {
            3 => "HEAD",
            7 => "POST",
            _ => "GET",
        };
        let consumed = cases::edge_consumed(url, 4096);
        let spec = cases::expected(case, url, 4096, sort, Dialect::Fastly);
        cases::same_origin(case, &consumed, &spec, sort)
            .map_err(|error| format!("corpus URL {url} breaks the invariant: {error}"))?;
        let filtered = cases::expected(case, url, 4096, false, Dialect::Fastly);
        let expected = if method == "POST" {
            url.clone()
        } else if sort && cases::admitted(url, 4096) && sorts(case, &filtered) {
            let query = filtered.split_once('?').map_or("", |(_, query)| query);
            let keys: Vec<&str> = query
                .split('&')
                .map(|segment| segment.split('=').next().unwrap_or_default())
                .collect();
            let mut unique = keys.clone();
            unique.sort_unstable();
            unique.dedup();
            if unique.len() != keys.len() {
                continue;
            }
            let modeled = falco_sort(&filtered);
            cases::same_origin(case, &consumed, &modeled, true)
                .map_err(|error| format!("falco's sort of {url} changes the answer: {error}"))?;
            modeled
        } else {
            spec
        };
        count += 1;
        let _ = writeln!(
            out,
            "// @scope: hash\n\
             sub test_url_{position} {{\n\
             \x20 testing.override_host(\"{HOST}\");\n\
             \x20 set req.method = \"{method}\";\n\
             \x20 set req.url = {{\"{url}\"}};\n\
             \x20 testing.call_subroutine(\"vcl_hash\");\n\
             \x20 assert.equal(req.url, {{\"{expected}\"}});\n\
             }}\n"
        );
    }
    Ok((out, count))
}

#[test]
fn falco_hands_on_the_urls_the_spec_expects() {
    let Some(falco) = std::env::var_os("SPECTA_FALCO").map(PathBuf::from) else {
        eprintln!("skipped: set SPECTA_FALCO to a falco binary to run this test");
        return;
    };
    let corpus = corpus();
    for sort in [false, true] {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("specta-cache-key-falco-sort-{sort}"));
        fs::create_dir_all(&dir).expect("the scratch directory exists");
        let main = format!(
            "{}\nsub vcl_recv {{\n  #FASTLY recv\n  return (lookup);\n}}\n\n\
             sub vcl_hash {{\n  call specta_filter;\n  set req.hash += req.url;\n  set req.hash += req.http.host;\n  #FASTLY hash\n  return (hash);\n}}\n",
            cases::vcl(sort, Dialect::Fastly)
        );
        let main_path = dir.join("main.vcl");
        fs::write(&main_path, main).expect("the VCL is written");
        let (tests, count) = tests(&corpus, sort).expect("the corpus keeps the invariant");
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
            report.contains(&format!("{count} passed, 0 failed")),
            "falco did not pass every test with sort {sort}:\n{report}"
        );
    }
}
