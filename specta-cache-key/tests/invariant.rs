//! The generated VCL may cost hit rate but never changes what the origin
//! reads. These tests run it through an interpreter that copies Vinyl's regex
//! semantics, and compare what each origin makes of a URL before and after:
//! hyper and serde for the Rust routes, models of S3 and CloudFront for the
//! others. They cover both dialects, with and without sorting, and run the
//! same URLs through models of the Akamai rule and the CloudFront settings.

#[path = "support/cases.rs"]
mod cases;
#[path = "support/edges.rs"]
mod edges;
#[path = "support/interpreter.rs"]
mod interpreter;

use proptest::{
    prelude::*,
    test_runner::{Config, RngAlgorithm, TestRng, TestRunner},
};

use cases::{CASES, EDGE_KEYS, HOST};
use edges::{AkamaiRule, CloudFrontBehaviors, encodes_a_read_key, glob_matches, without};
use interpreter::Program;
use specta_cache_key::{Akamai, CloudFront, Dialect};

const SEED: [u8; 32] = *b"specta-vcl never changes answers";

/// The dialects and sort settings under test.
const VARIANTS: [(Dialect, bool); 4] = [
    (Dialect::Vinyl, false),
    (Dialect::Vinyl, true),
    (Dialect::Fastly, false),
    (Dialect::Fastly, true),
];

fn program(sort: bool, dialect: Dialect) -> Program {
    Program::parse(&cases::vcl(sort, dialect), "specta").expect("the generated VCL parses")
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
    for (dialect, sort) in VARIANTS {
        let program = program(sort, dialect);
        let result = runner().run(&cases::urls(), |(index, url)| {
            let case = CASES
                .get(index)
                .ok_or_else(|| TestCaseError::fail("no case"))?;
            let filtered = run(&program, "GET", &url)?;
            let expected = cases::expected(case, &url, 4096, sort, dialect);
            prop_assert_eq!(&filtered, &expected, "{} sort {}: {}", dialect, sort, url);
            Ok(())
        });
        assert!(result.is_ok(), "{dialect} sort {sort}: {result:?}");
    }
}

#[test]
fn the_origin_reads_the_same_query_before_and_after() {
    for (dialect, sort) in VARIANTS {
        let program = program(sort, dialect);
        let result = runner().run(&cases::urls(), |(index, url)| {
            let case = CASES
                .get(index)
                .ok_or_else(|| TestCaseError::fail("no case"))?;
            let filtered = run(&program, "GET", &url)?;
            let consumed = cases::edge_consumed(&url, 4096);
            cases::same_origin(case, &consumed, &filtered, sort).map_err(|error| {
                TestCaseError::fail(format!(
                    "{dialect} sort {sort}: {url} -> {filtered}: {error}"
                ))
            })?;
            Ok(())
        });
        assert!(result.is_ok(), "{dialect} sort {sort}: {result:?}");
    }
}

#[test]
fn the_filter_is_idempotent_and_leaves_other_methods_alone() {
    for (dialect, sort) in VARIANTS {
        let program = program(sort, dialect);
        let result = runner().run(&cases::urls(), |(_, url)| {
            let filtered = run(&program, "GET", &url)?;
            prop_assert_eq!(&run(&program, "GET", &filtered)?, &filtered, "url: {}", url);
            prop_assert_eq!(&run(&program, "HEAD", &url)?, &filtered, "url: {}", url);
            for method in ["POST", "PUT", "DELETE", "OPTIONS"] {
                prop_assert_eq!(&run(&program, method, &url)?, &url, "{} {}", method, url);
            }
            Ok(())
        });
        assert!(result.is_ok(), "{dialect} sort {sort}: {result:?}");
    }
}

#[test]
fn long_urls_stop_at_max_url_len() {
    let program = program(false, Dialect::Vinyl);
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
fn the_edge_keys_go_from_every_url_the_guard_admits() {
    for (dialect, sort) in VARIANTS {
        let program = program(sort, dialect);
        for (url, expected) in [
            ("/pages?token=1&a=2", "/pages?a=2"),
            ("/pages?a=2&token=1&token&b", "/pages?a=2&b"),
            ("/pages?token=1&token=2", "/pages?"),
            ("/pages?token=1&&b", "/pages?&b"),
            ("/pages?&a&tokenx=1", "/pages?&a&tokenx=1"),
            ("/pages?a=?token=1&token=2", "/pages?a=?token=1"),
            (
                "/media/clip.mp4?token=1&X-Amz-Signature=x&utm_source=y",
                "/media/clip.mp4?X-Amz-Signature=x&utm_source=y",
            ),
            ("/page?token=1&cursor=x", "/page?cursor=x"),
            ("/page?cursor=x#&token=1", "/page?cursor=x#&token=1"),
        ] {
            assert_eq!(
                run(&program, "GET", url).expect("the URL runs"),
                expected,
                "{dialect} sort {sort}: {url}"
            );
            assert_eq!(
                run(&program, "POST", url).expect("the URL runs"),
                url,
                "{dialect} sort {sort}: POST {url}"
            );
        }
    }
}

#[test]
fn unrouted_paths_are_left_alone() {
    let program = program(false, Dialect::Vinyl);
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

#[test]
fn an_akamai_cache_key_never_joins_urls_the_origin_tells_apart() {
    let rule = Akamai::default()
        .edge_keys(EDGE_KEYS.iter().copied())
        .export(&cases::routes())
        .expect("the route table is valid");
    let rule = AkamaiRule::parse(&rule);
    let result = runner().run(&cases::urls(), |(index, url)| {
        let case = CASES
            .get(index)
            .ok_or_else(|| TestCaseError::fail("no case"))?;
        // A client never sends a fragment, so an edge never sees one.
        if url.contains('#') {
            return Ok(());
        }
        let (forwarded, keyed) = rule.apply(&url);
        cases::same_origin(case, &forwarded, &keyed, false).map_err(|error| {
            TestCaseError::fail(format!(
                "{url}: forwarded {forwarded}, keyed {keyed}: {error}"
            ))
        })?;
        Ok(())
    });
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn cloudfront_forwards_what_the_origin_reads() {
    for signed_urls in [false, true] {
        let mut edge: Vec<&str> = EDGE_KEYS.to_vec();
        if signed_urls {
            edge.extend(["Expires", "Key-Pair-Id", "Policy", "Signature"]);
        }
        let behaviors = CloudFront::default()
            .signed_urls(signed_urls)
            .edge_keys(EDGE_KEYS.iter().copied())
            .export(&cases::routes())
            .expect("the route table is valid");
        let behaviors = CloudFrontBehaviors::parse(&behaviors);
        let result = runner().run(&cases::urls(), |(index, url)| {
            let case = CASES
                .get(index)
                .ok_or_else(|| TestCaseError::fail("no case"))?;
            // A client never sends a fragment, so an edge never sees one.
            if url.contains('#') {
                return Ok(());
            }
            // The edge consumes its keys before the cache key is built.
            let consumed = without(&url, &edge);
            // Gaps the documentation states: an encoded spelling of a key the
            // origin reads, and a query the origin would reject for a byte in
            // a parameter CloudFront drops.
            if encodes_a_read_key(case, &url) || http::Uri::try_from(consumed.as_str()).is_err() {
                return Ok(());
            }
            let forwarded = behaviors.apply(&consumed);
            cases::same_origin(case, &consumed, &forwarded, false).map_err(|error| {
                TestCaseError::fail(format!(
                    "signed {signed_urls}: {url}: forwarded {forwarded}: {error}"
                ))
            })?;
            Ok(())
        });
        assert!(result.is_ok(), "signed {signed_urls}: {result:?}");
    }
}

#[test]
fn glob_patterns_match_like_cloudfront_and_akamai() {
    for (pattern, path, matches) in [
        ("/media/*", "/media/a", true),
        ("/media/*", "/media/a/b", true),
        ("/media/*", "/media/", true),
        ("/media/*", "/medias/a", false),
        ("/live/*/playlist.m3u8", "/live/a/b/playlist.m3u8", true),
        ("/live/*/playlist.m3u8", "/live/a/playlist.m3u8x", false),
        ("/a??.jpg", "/abc.jpg", true),
        ("/a??.jpg", "/ab.jpg", false),
        ("/page", "/Page", false),
    ] {
        assert_eq!(glob_matches(pattern, path), matches, "{pattern} {path}");
    }
}
