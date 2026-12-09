//! The routes and URLs the tests run through the generated VCL.

use std::{cmp::Ordering, fmt::Debug};

use proptest::{collection::vec, prelude::*, sample::select};
use serde::{Deserialize, de::DeserializeOwned};
use specta::Type;
use specta_vcl::{Route, Vcl};

/// The host every test request is sent to.
pub const HOST: &str = "example.com";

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
    /// Every key the route's type reads, aliases included.
    pub names: &'static [&'static str],
    /// Whether every key takes a single value, so the route is sorted when
    /// sorting is on.
    pub sortable: bool,
    /// Whether the route's type deserializes two queries the same way.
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

/// The routes, with a concrete path for the templated one.
pub const CASES: &[Case] = &[
    Case {
        path: "/page",
        names: &["sort", "cursor", "cursorName", "limit", "initial"],
        sortable: true,
        compare: compare::<Page>,
    },
    Case {
        path: "/search",
        names: &["q", "page", "p", "pg"],
        sortable: true,
        compare: compare::<Search>,
    },
    Case {
        path: "/tags",
        names: &["tag", "kind"],
        sortable: false,
        compare: compare::<Tags>,
    },
    Case {
        path: "/outer",
        names: &["a", "b", "c.d"],
        sortable: true,
        compare: compare::<Outer>,
    },
    Case {
        path: "/live/main/playlist.m3u8",
        names: &["_HLS_msn", "_HLS_part", "_HLS_skip"],
        sortable: true,
        compare: compare::<Reload>,
    },
    Case {
        path: "/odd",
        names: &["a.b", "x y", "café", "p=q"],
        sortable: true,
        compare: compare::<Odd>,
    },
];

/// The VCL for every route in [`CASES`], sorting kept parameters when `sort`
/// is set.
pub fn vcl(sort: bool) -> String {
    Vcl::default()
        .sort_params(sort)
        .route(Route::get("/page").query::<Page>())
        .route(Route::get("/search").query::<Search>())
        .route(Route::get("/tags").query::<Tags>())
        .route(Route::get("/outer").query::<Outer>())
        .route(Route::get("/live/{stream}/playlist.m3u8").query::<Reload>())
        .route(Route::get("/odd").query::<Odd>())
        .export()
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

/// The URL the generated VCL should produce for a GET to `url` on `case`:
/// the path, its `?`, and the segments whose key the route reads or holds
/// `%` or `+`, in order, or sorted when `sort` is set and the route is
/// sortable. A URL the guard refuses comes back unchanged.
pub fn expected(case: &Case, url: &str, max_len: usize, sort: bool) -> String {
    let Some(query) = url
        .strip_prefix(case.path)
        .and_then(|rest| rest.strip_prefix('?'))
    else {
        return url.to_string();
    };
    let admitted = url.len() <= max_len
        && !url.contains('#')
        && query
            .bytes()
            .all(|byte| matches!(byte, 0x21 | 0x24..=0x3b | 0x3d | 0x3f..=0x7e));
    if !admitted {
        return url.to_string();
    }
    let mut kept: Vec<&str> = query
        .split('&')
        .filter(|segment| {
            let key = segment.split('=').next().unwrap_or_default();
            !segment.is_empty() && (case.names.contains(&key) || key.contains(['%', '+']))
        })
        .collect();
    if sort && case.sortable {
        kept.sort_by(|a, b| compare_params(a, b));
    }
    format!("{}?{}", case.path, kept.join("&"))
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
/// both or neither, both have a query or neither does, and the route's type
/// deserializes both queries to the same value, or fails on both as closely
/// as `errors` asks.
pub fn same_origin(case: &Case, before: &str, after: &str, errors: Errors) -> Result<(), String> {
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
