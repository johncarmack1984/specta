//! The routes and URLs the tests run through the generated VCL.

use std::{cmp::Ordering, fmt::Debug};

use proptest::{collection::vec, prelude::*, sample::select};
use serde::{Deserialize, de::DeserializeOwned};
use specta::Type;
use specta_cache_key::{CloudFrontQueryStrings, Dialect, Profile, Route, Routes, Vcl};

/// The host every test request is sent to.
pub const HOST: &str = "example.com";

/// The keys the edge in the tests reads and then removes, as a token check
/// would. No route's origin reads them.
pub const EDGE_KEYS: &[&str] = &["token"];

/// vegify's catalog page.
#[derive(Type, Deserialize, Debug, PartialEq, Default)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase", default)]
pub struct Page {
    sort: Sort,
    cursor: Option<String>,
    cursor_name: Option<String>,
    limit: Option<u32>,
    initial: Option<String>,
}

#[derive(Type, Deserialize, Debug, PartialEq, Default)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase")]
enum Sort {
    #[default]
    Newest,
    Oldest,
    NameAsc,
    NameDesc,
}

#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
pub struct Search {
    q: String,
    #[serde(alias = "p", alias = "pg")]
    page: Option<u32>,
}

/// A list field, which `serde_html_form` fills from repeated keys.
#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
pub struct Tags {
    #[serde(default)]
    tag: Vec<String>,
    kind: Option<String>,
}

#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
pub struct Outer {
    a: Option<String>,
    #[serde(flatten)]
    inner: Inner,
}

#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
pub struct Inner {
    b: Option<String>,
    #[serde(rename = "c.d")]
    cd: Option<String>,
}

/// A low-latency HLS playlist request's delivery directives.
#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
pub struct Reload {
    #[serde(rename = "_HLS_msn")]
    msn: Option<u64>,
    #[serde(rename = "_HLS_part")]
    part: Option<u64>,
    #[serde(rename = "_HLS_skip")]
    skip: Option<HlsSkip>,
}

#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
enum HlsSkip {
    #[serde(rename = "YES")]
    Yes,
    #[serde(rename = "v2")]
    V2,
}

/// Keys a client can only send percent-encoded or with `+`.
#[derive(Type, Deserialize, Debug, PartialEq)]
#[specta(collect = false)]
pub struct Odd {
    #[serde(rename = "a.b")]
    dotted: Option<String>,
    #[serde(rename = "x y")]
    spaced: Option<String>,
    #[serde(rename = "café")]
    accented: Option<String>,
    #[serde(rename = "p=q")]
    equals: Option<String>,
}

/// One route under test.
pub struct Case {
    /// The URL path requests use.
    pub path: &'static str,
    /// Every key the route's origin reads, aliases included.
    pub names: &'static [&'static str],
    /// Whether the origin matches keys without regard to ASCII case.
    pub ignore_case: bool,
    /// Keys whose presence leaves the URL alone, such as a signature.
    pub passthrough: &'static [&'static str],
    /// Whether every key takes a single value, so the route is sorted when
    /// sorting is on.
    pub sortable: bool,
    /// Whether the origin reads two queries the same way.
    pub compare: fn(Option<&str>, Option<&str>, Errors) -> Result<(), String>,
}

/// How closely two failed deserializations must agree.
#[derive(Debug, Clone, Copy)]
pub enum Errors {
    /// The same message: the order of the kept parameters is unchanged.
    Exact,
    /// Both fail: sorting can change which bad parameter serde reports first.
    Kind,
}

/// Deserializes both queries as `T` with each format axum offers and
/// compares the results.
fn compare<T: DeserializeOwned + Debug + PartialEq>(
    before: Option<&str>,
    after: Option<&str>,
    errors: Errors,
) -> Result<(), String> {
    let (before, after) = (before.unwrap_or_default(), after.unwrap_or_default());
    let urlencoded =
        |query| serde_urlencoded::from_str::<T>(query).map_err(|error| error.to_string());
    let html_form =
        |query| serde_html_form::from_str::<T>(query).map_err(|error| error.to_string());
    let checks = [
        ("serde_urlencoded", urlencoded(before), urlencoded(after)),
        ("serde_html_form", html_form(before), html_form(after)),
    ];
    for (format, before, after) in checks {
        let same = match (errors, &before, &after) {
            (_, Ok(before), Ok(after)) => before == after,
            (Errors::Exact, Err(before), Err(after)) => before == after,
            (Errors::Kind, Err(_), Err(_)) => true,
            _ => false,
        };
        if !same {
            return Err(format!("{format}: {before:?} became {after:?}"));
        }
    }
    Ok(())
}

/// Every parameter S3 or MinIO may act on: the names in botocore's S3 model,
/// MinIO's additions, the SDKs' `x-id`, and the presigned-URL parameters.
const S3_KEYS: &[&str] = &[
    "abac",
    "accelerate",
    "acl",
    "analytics",
    "annotation",
    "annotation-prefix",
    "annotationName",
    "attributes",
    "bucket-region",
    "continuation-token",
    "cors",
    "default-storage-class",
    "delete",
    "delimiter",
    "encoding-type",
    "encryption",
    "fetch-owner",
    "id",
    "intelligent-tiering",
    "inventory",
    "key-marker",
    "legal-hold",
    "lifecycle",
    "list-type",
    "location",
    "logging",
    "marker",
    "max-annotation-results",
    "max-buckets",
    "max-directory-buckets",
    "max-keys",
    "max-parts",
    "max-uploads",
    "metadataAnnotationTable",
    "metadataConfiguration",
    "metadataInventoryTable",
    "metadataJournalTable",
    "metadataTable",
    "metrics",
    "notification",
    "object-lock",
    "ownershipControls",
    "part",
    "part-number-marker",
    "partNumber",
    "policy",
    "policyStatus",
    "prefix",
    "publicAccessBlock",
    "renameObject",
    "replication",
    "requestPayment",
    "response-cache-control",
    "response-content-disposition",
    "response-content-encoding",
    "response-content-language",
    "response-content-type",
    "response-expires",
    "restore",
    "retention",
    "select",
    "select-type",
    "session",
    "start-after",
    "tagging",
    "torrent",
    "upload-id-marker",
    "uploadId",
    "uploads",
    "version-id-marker",
    "versionId",
    "versioning",
    "versions",
    "website",
    "events",
    "lambdaArn",
    "replication-check",
    "replication-metrics",
    "replication-reset",
    "replication-reset-status",
    "x-id",
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-Expires",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
    "X-Amz-Security-Token",
    "AWSAccessKeyId",
    "Signature",
    "Expires",
];

/// The parameters of a presigned URL, whose signature covers the whole query.
const S3_PRESIGNED: &[&str] = &[
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-Expires",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
    "X-Amz-Security-Token",
    "AWSAccessKeyId",
    "Signature",
    "Expires",
];

/// The query strings the test CloudFront policies forward: `v` from the cache
/// policy, `w` from the origin request policy, and the signed-URL parameters.
const CLOUDFRONT_KEYS: &[&str] = &["v", "w", "Expires", "Signature", "Key-Pair-Id", "Policy"];

/// The parameters of a CloudFront signed URL.
const CLOUDFRONT_SIGNATURE: &[&str] = &["Expires", "Signature", "Key-Pair-Id", "Policy"];

/// The decoded `(key, value)` pairs of a query, in order.
fn pairs(query: Option<&str>) -> Vec<(String, String)> {
    serde_urlencoded::from_str(query.unwrap_or_default()).unwrap_or_default()
}

/// How an origin that may check a signature over the query reads it: when
/// either query carries one of `signature` (decoded, in any case), any change
/// to the query can break or change the check, so the queries must match
/// exactly; otherwise the origin acts only on the pairs `reads` accepts, in
/// order.
fn compare_signed(
    before: Option<&str>,
    after: Option<&str>,
    signature: &[&str],
    reads: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let signed = |query: Option<&str>| {
        pairs(query)
            .iter()
            .any(|(key, _)| signature.iter().any(|name| name.eq_ignore_ascii_case(key)))
    };
    if signed(before) || signed(after) {
        return if before == after {
            Ok(())
        } else {
            Err(format!(
                "a signed query changed: {before:?} became {after:?}"
            ))
        };
    }
    let read = |query: Option<&str>| {
        pairs(query)
            .into_iter()
            .filter(|(key, _)| reads(key))
            .collect::<Vec<_>>()
    };
    let (before, after) = (read(before), read(after));
    if before == after {
        Ok(())
    } else {
        Err(format!(
            "the pairs the origin reads changed: {before:?} became {after:?}"
        ))
    }
}

/// Amazon S3: it acts on its own parameters, in any case, and ignores the
/// rest unless the query is presigned.
fn compare_s3(before: Option<&str>, after: Option<&str>, _: Errors) -> Result<(), String> {
    compare_signed(before, after, S3_PRESIGNED, |key| {
        S3_KEYS.iter().any(|name| name.eq_ignore_ascii_case(key))
    })
}

/// A CloudFront distribution whose policy allowlists [`CLOUDFRONT_KEYS`] and
/// checks signed URLs.
fn compare_cloudfront(before: Option<&str>, after: Option<&str>, _: Errors) -> Result<(), String> {
    compare_signed(before, after, CLOUDFRONT_SIGNATURE, |key| {
        CLOUDFRONT_KEYS.contains(&key)
    })
}

/// The routes, with a concrete path for the templated one.
pub const CASES: &[Case] = &[
    Case {
        path: "/page",
        names: &["sort", "cursor", "cursorName", "limit", "initial"],
        ignore_case: false,
        passthrough: &[],
        sortable: true,
        compare: compare::<Page>,
    },
    Case {
        path: "/search",
        names: &["q", "page", "p", "pg"],
        ignore_case: false,
        passthrough: &[],
        sortable: true,
        compare: compare::<Search>,
    },
    Case {
        path: "/tags",
        names: &["tag", "kind"],
        ignore_case: false,
        passthrough: &[],
        sortable: false,
        compare: compare::<Tags>,
    },
    Case {
        path: "/outer",
        names: &["a", "b", "c.d"],
        ignore_case: false,
        passthrough: &[],
        sortable: true,
        compare: compare::<Outer>,
    },
    Case {
        path: "/live/main/playlist.m3u8",
        names: &["_HLS_msn", "_HLS_part", "_HLS_skip"],
        ignore_case: false,
        passthrough: &[],
        sortable: true,
        compare: compare::<Reload>,
    },
    Case {
        path: "/odd",
        names: &["a.b", "x y", "café", "p=q"],
        ignore_case: false,
        passthrough: &[],
        sortable: true,
        compare: compare::<Odd>,
    },
    Case {
        path: "/media/clip.mp4",
        names: S3_KEYS,
        ignore_case: true,
        passthrough: S3_PRESIGNED,
        sortable: false,
        compare: compare_s3,
    },
    Case {
        path: "/cdn/app.js",
        names: CLOUDFRONT_KEYS,
        ignore_case: false,
        passthrough: CLOUDFRONT_SIGNATURE,
        sortable: false,
        compare: compare_cloudfront,
    },
];

/// The route table for every route in [`CASES`].
pub fn routes() -> Routes {
    Routes::new()
        .route(Route::get("/page").query::<Page>())
        .route(Route::get("/search").query::<Search>())
        .route(Route::get("/tags").query::<Tags>())
        .route(Route::get("/outer").query::<Outer>())
        .route(Route::get("/live/{stream}/playlist.m3u8").query::<Reload>())
        .route(Route::get("/odd").query::<Odd>())
        .route(Route::get("/media/{key}").profile(Profile::s3()))
        .route(Route::get("/cdn/{key}").profile(Profile::cloudfront(
            CloudFrontQueryStrings::Allowlist(vec!["v".to_string()]),
            CloudFrontQueryStrings::Allowlist(vec!["w".to_string()]),
            true,
        )))
}

/// The VCL for [`routes`] in `dialect`, dropping [`EDGE_KEYS`] and sorting
/// kept parameters when `sort` is set.
pub fn vcl(sort: bool, dialect: Dialect) -> String {
    Vcl::default()
        .dialect(dialect)
        .sort_params(sort)
        .edge_keys(EDGE_KEYS.iter().copied())
        .export(&routes())
        .expect("the route table is valid")
}

const JUNK: &[&str] = &[
    "utm_source",
    "fbclid",
    "gclid",
    "_",
    "pagex",
    "sor",
    "cursor_name",
    "Sort",
    "PAGE",
    "a",
    "c",
    "msn",
    "x",
    "",
];

const VALUES: &[&str] = &[
    "",
    "=",
    "=1",
    "=v",
    "=a%26b",
    "=x=y",
    "=?q",
    "=a+b",
    "=%41",
    "=nameAsc",
    "=YES",
    "=12x",
    "=%E2%9C%93",
    "=v2",
];

/// Spellings of `name` that `form_urlencoded` decodes back to it.
fn encoded(name: &'static str) -> impl Strategy<Value = String> {
    let all: String = name.bytes().map(|byte| format!("%{byte:02X}")).collect();
    let first = name
        .bytes()
        .next()
        .map(|byte| format!("%{byte:02X}{}", name.get(1..).unwrap_or_default()))
        .unwrap_or_default();
    select(vec![all, first, name.replace(' ', "+")])
}

fn segment(names: &'static [&'static str]) -> impl Strategy<Value = String> {
    let key = prop_oneof![
        4 => select(names).prop_map(str::to_string),
        3 => select(JUNK).prop_map(str::to_string),
        2 => select(names).prop_flat_map(encoded),
        1 => select(names).prop_map(str::to_uppercase),
        1 => select(names).prop_map(str::to_lowercase),
        1 => select(EDGE_KEYS).prop_map(str::to_string),
    ];
    (key, select(VALUES)).prop_map(|(key, value)| format!("{key}{value}"))
}

/// Endings the guard must refuse to rewrite past.
const TAILS: &[&str] = &["#frag", "&q=\"x\"", "&y=a b", "&z=<>", "&w=caf\u{e9}"];

/// A request URL for one of [`CASES`], with the case's index.
pub fn urls() -> impl Strategy<Value = (usize, String)> {
    (0..CASES.len()).prop_flat_map(|index| {
        let names = CASES.get(index).map_or(&[][..], |case| case.names);
        let path = CASES.get(index).map_or("/", |case| case.path);
        // A fragment can also hide a key the route reads: hyper never sees
        // it, so the filter must not bring it into the query.
        let tail = prop_oneof![
            12 => Just(String::new()),
            1 => select(TAILS).prop_map(str::to_string),
            1 => select(names).prop_map(|name| format!("#&{name}=1")),
        ];
        let query = prop_oneof![
            1 => Just(String::new()),
            1 => Just("?".to_string()),
            12 => (vec(segment(names), 1..8), tail)
                .prop_map(|(segments, tail)| format!("?{}{tail}", segments.join("&"))),
        ];
        (
            Just(index),
            query.prop_map(move |query| format!("{path}{query}")),
        )
    })
}

/// Whether the generated VCL rewrites `url` at all: it has a query, is at
/// most `max_len` bytes, holds no `#`, and its query holds only bytes hyper
/// accepts.
pub fn admitted(url: &str, max_len: usize) -> bool {
    url.split_once('?').is_some_and(|(_, query)| {
        url.len() <= max_len
            && !url.contains('#')
            && query
                .bytes()
                .all(|byte| matches!(byte, 0x21 | 0x24..=0x3b | 0x3d | 0x3f..=0x7e))
    })
}

/// Whether a query segment's key, as sent, is one of [`EDGE_KEYS`].
fn is_edge_segment(segment: &str) -> bool {
    EDGE_KEYS.contains(&segment.split('=').next().unwrap_or_default())
}

/// `url` after the edge consumes its keys: the segments whose key is one of
/// [`EDGE_KEYS`] removed, every other byte kept, for a URL the VCL rewrites.
/// The origin's answer to this is the one the VCL must preserve.
pub fn edge_consumed(url: &str, max_len: usize) -> String {
    match url.split_once('?') {
        Some((path, query)) if admitted(url, max_len) => {
            let kept: Vec<&str> = query.split('&').filter(|s| !is_edge_segment(s)).collect();
            format!("{path}?{}", kept.join("&"))
        }
        _ => url.to_string(),
    }
}

/// The URL the generated VCL should produce for a GET to `url` on `case`:
/// the edge's keys dropped, then the path, its `?`, and the segments whose
/// key the route reads or holds `%` or `+`, in order, or sorted when `sort`
/// is set and the route is sortable, the way `dialect` sorts. A URL the guard
/// refuses comes back unchanged, and one that may carry a passthrough key
/// comes back with only the edge's keys dropped.
pub fn expected(case: &Case, url: &str, max_len: usize, sort: bool, dialect: Dialect) -> String {
    if !admitted(url, max_len) {
        return url.to_string();
    }
    let url = edge_consumed(url, max_len);
    let Some(query) = url
        .strip_prefix(case.path)
        .and_then(|rest| rest.strip_prefix('?'))
    else {
        return url;
    };
    if passes_through(case, query) {
        return url.clone();
    }
    let reads = |key: &str| {
        case.names.iter().any(|name| {
            if case.ignore_case {
                name.eq_ignore_ascii_case(key)
            } else {
                *name == key
            }
        })
    };
    let mut kept: Vec<&str> = query
        .split('&')
        .filter(|segment| {
            let key = segment.split('=').next().unwrap_or_default();
            !segment.is_empty() && (reads(key) || key.contains(['%', '+']))
        })
        .collect();
    if sort && case.sortable {
        match dialect {
            Dialect::Vinyl => kept.sort_by(|a, b| compare_params(a, b)),
            _ => {
                let unencoded = kept.iter().all(|segment| !segment.contains(['%', '+']));
                if kept.len() >= 2 && kept.len() < 32 && unencoded {
                    kept.sort_by_key(|segment| segment.split('=').next().unwrap_or_default());
                }
            }
        }
    }
    format!("{}?{}", case.path, kept.join("&"))
}

/// Whether the route leaves `query` alone because it may carry one of the
/// case's passthrough keys: one of them, in any case, right after a `?` or
/// `&`, or any key there holding `%` or `+`, which could decode to one.
fn passes_through(case: &Case, query: &str) -> bool {
    if case.passthrough.is_empty() {
        return false;
    }
    let starts =
        std::iter::once(0).chain(query.match_indices(['?', '&']).map(|(index, _)| index + 1));
    starts.into_iter().any(|start| {
        let rest = query.get(start..).unwrap_or_default();
        let named = case.passthrough.iter().any(|name| {
            rest.get(..name.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(name))
                && matches!(rest.as_bytes().get(name.len()), None | Some(b'=' | b'&'))
        });
        let key = rest.split(['=', '&']).next().unwrap_or_default();
        named || key.contains(['%', '+'])
    })
}

/// `std.querysort`'s order: bytes up to the shorter parameter, so one that is
/// a prefix of the other compares equal and may come out either way.
pub fn compare_params(a: &str, b: &str) -> Ordering {
    a.bytes()
        .zip(b.bytes())
        .find(|(x, y)| x != y)
        .map_or(Ordering::Equal, |(x, y)| x.cmp(&y))
}

/// Whether the origin reads `after` the way it reads `before`: hyper accepts
/// both or neither, both have a query or neither does, and the route's origin
/// reads both queries the same way. When the VCL `sorted` the parameters, two
/// failed deserializations need only both fail, since sorting can change
/// which bad parameter serde reports first.
pub fn same_origin(case: &Case, before: &str, after: &str, sorted: bool) -> Result<(), String> {
    let errors = if sorted { Errors::Kind } else { Errors::Exact };
    match (http::Uri::try_from(before), http::Uri::try_from(after)) {
        (Err(_), Err(_)) => Ok(()),
        (Ok(before), Ok(after)) => {
            if before.query().is_some() != after.query().is_some() {
                return Err("the query appeared or disappeared".to_string());
            }
            (case.compare)(before.query(), after.query(), errors)
        }
        (before, after) => Err(format!(
            "hyper accepted {} before and {} after",
            before.is_ok(),
            after.is_ok()
        )),
    }
}
