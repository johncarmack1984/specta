//! The generated VCL may cost hit rate but never changes what the origin
//! reads. These tests run it through an interpreter that copies Vinyl's regex
//! semantics, and compare what hyper and serde make of each URL before and
//! after, with sorting off and on.

#[path = "support/cases.rs"]
mod cases;
#[path = "support/interpreter.rs"]
mod interpreter;

use proptest::{
    prelude::*,
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, Errors, HOST};
use interpreter::Program;

const SEED: [u8; 32] = *b"specta-vcl never changes answers";

fn program(sort: bool) -> Program {
    Program::parse(&cases::vcl(sort), "specta").expect("the generated VCL parses")
}

fn runner() -> TestRunner {
    TestRunner::new_with_rng(
        Config {
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, &SEED),
    )
}

fn run(program: &Program, method: &str, url: &str) -> Result<String, TestCaseError> {
    let bytes = program
        .run(method, HOST, url.as_bytes())
        .map_err(TestCaseError::fail)?;
    String::from_utf8(bytes).map_err(|error| TestCaseError::fail(error.to_string()))
}

#[test]
fn the_filter_keeps_exactly_the_keys_the_route_reads() {
    for sort in [false, true] {
        let program = program(sort);
        let result = runner().run(&cases::urls(), |(index, url)| {
            let case = CASES
                .get(index)
                .ok_or_else(|| TestCaseError::fail("no case"))?;
            let filtered = run(&program, "GET", &url)?;
            let expected = cases::expected(case, &url, 4096, sort);
            prop_assert_eq!(&filtered, &expected, "sort: {} url: {}", sort, url);
            Ok(())
        });
        assert!(result.is_ok(), "sort: {sort}: {result:?}");
    }
}

#[test]
fn the_origin_reads_the_same_query_before_and_after() {
    for (sort, errors) in [(false, Errors::Exact), (true, Errors::Kind)] {
        let program = program(sort);
        let result = runner().run(&cases::urls(), |(index, url)| {
            let case = CASES
                .get(index)
                .ok_or_else(|| TestCaseError::fail("no case"))?;
            let filtered = run(&program, "GET", &url)?;
            cases::same_origin(case, &url, &filtered, errors).map_err(|error| {
                TestCaseError::fail(format!("sort: {sort}: {url} -> {filtered}: {error}"))
            })?;
            Ok(())
        });
        assert!(result.is_ok(), "sort: {sort}: {result:?}");
    }
}

#[test]
fn the_filter_is_idempotent_and_leaves_other_methods_alone() {
    for sort in [false, true] {
        let program = program(sort);
        let result = runner().run(&cases::urls(), |(_, url)| {
            let filtered = run(&program, "GET", &url)?;
            prop_assert_eq!(&run(&program, "GET", &filtered)?, &filtered, "url: {}", url);
            prop_assert_eq!(&run(&program, "HEAD", &url)?, &filtered, "url: {}", url);
            for method in ["POST", "PUT", "DELETE", "OPTIONS"] {
                prop_assert_eq!(&run(&program, method, &url)?, &url, "{} {}", method, url);
            }
            Ok(())
        });
        assert!(result.is_ok(), "sort: {sort}: {result:?}");
    }
}

#[test]
fn long_urls_stop_at_max_url_len() {
    let program = program(false);
    let case = CASES.first().expect("a case");
    for len in [4095_usize, 4096, 4097, 8192] {
        let mut url = format!("{}?cursor=x&utm_source=", case.path);
        let padding = len.saturating_sub(url.len());
        url.push_str(&"j".repeat(padding));
        let filtered = run(&program, "GET", &url).expect("the URL runs");
        let expected = if url.len() <= 4096 {
            format!("{}?cursor=x", case.path)
        } else {
            url.clone()
        };
        assert_eq!(filtered, expected, "length {}", url.len());
    }
}

#[test]
fn unrouted_paths_are_left_alone() {
    let program = program(false);
    for url in [
        "/pages?utm_source=x",
        "/page/extra?utm_source=x",
        "/live/main/sub/playlist.m3u8?utm_source=x",
        "/live//playlist.m3u8?utm_source=x",
        "/PAGE?utm_source=x",
    ] {
        assert_eq!(run(&program, "GET", url).expect("the URL runs"), url);
    }
}
