// specta-vcl: cache key configuration that keeps only the query parameters a route's origins read.

use std::{fmt, fmt::Write as _};

use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use specta::Type;
use specta_vcl::{
    Akamai, CloudFront, CloudFrontQueryStrings, Dialect, Profile, Route, Routes, Vcl,
};

use crate::serde_deserialize_keys::{
    BlockingReload, Extra, OpenMap, Outer, Page, PageFrom, Paged, Search, Skips, Strict, TagFilter,
    Values, WithOptionalFlatten,
};

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct UserQuery {
    tab: Option<String>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct MeQuery {
    fields: Option<String>,
}

#[test]
fn route_table() {
    let routes = Routes::new()
        .route(Route::get("/api/content/recipes").query::<Page>())
        .route(Route::get("/api/content/ingredients").query::<Page>())
        .route(Route::get("/live/{stream}/playlist.m3u8").query::<BlockingReload>())
        .route(Route::get("/search").query::<Search>().query::<Extra>())
        .route(Route::get("/items").query::<Paged<TagFilter>>())
        .route(Route::get("/users/{id}").query::<UserQuery>())
        .route(Route::get("/users/me").query::<MeQuery>())
        .route(Route::get("/files/{name}").untouched())
        .route(Route::get("/files/latest").query::<Page>())
        .route(Route::get("/open").query::<OpenMap>())
        .route(Route::get("/strict").query::<Strict>());
    let vcl = Vcl::default()
        .header("vegify's catalog and a live playlist.")
        .export(&routes)
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-route-table", vcl);
}

/// Origins that aren't Rust: an S3 bucket, CloudFront distributions with and
/// without signed URLs, a shield that reads parameters of its own, and
/// origins that may read anything.
fn origins() -> Routes {
    Routes::new()
        .route(Route::get("/media/{key}").profile(Profile::s3()))
        .route(Route::get("/cdn/{key}").profile(Profile::cloudfront(
            CloudFrontQueryStrings::Allowlist(vec!["v".to_string()]),
            CloudFrontQueryStrings::Allowlist(vec!["w".to_string()]),
            true,
        )))
        .route(Route::get("/assets/{key}").profile(Profile::cloudfront(
            CloudFrontQueryStrings::None,
            CloudFrontQueryStrings::None,
            false,
        )))
        .route(
            Route::get("/images/{key}")
                .profile(Profile::s3())
                .profile(Profile::keys("image shield", ["width", "height", "fit"])),
        )
        .route(Route::get("/legacy/{key}").profile(Profile::cloudfront(
            CloudFrontQueryStrings::All,
            CloudFrontQueryStrings::None,
            false,
        )))
        .route(Route::get("/api/{key}").profile(Profile::cloudfront(
            CloudFrontQueryStrings::None,
            CloudFrontQueryStrings::AllExcept(vec!["utm_source".to_string()]),
            false,
        )))
        .route(Route::get("/feed").profile(Profile::everything(
            "feed service",
            "it forwards the query to partners",
        )))
}

#[test]
fn origins_that_are_not_rust() {
    let vcl = Vcl::default()
        .export(&origins())
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-origins", vcl);
}

/// Routes with an edge token: two templates whose path patterns overlap
/// only on CloudFront and Akamai, a list route, an S3 bucket and an origin
/// that may read anything.
fn edge_routes() -> Routes {
    Routes::new()
        .route(Route::get("/api/content/recipes").query::<Page>())
        .route(Route::get("/live/{stream}/playlist.m3u8").query::<BlockingReload>())
        .route(Route::get("/items").query::<Paged<TagFilter>>())
        .route(Route::get("/users/{id}").query::<UserQuery>())
        .route(Route::get("/users/{id}/posts").query::<MeQuery>())
        .route(Route::get("/media/{key}").profile(Profile::s3()))
        .route(Route::get("/feed").profile(Profile::everything(
            "feed service",
            "it forwards the query to partners",
        )))
}

#[test]
fn edge_keys() {
    let vcl = Vcl::default()
        .edge_keys(["token"])
        .export(&edge_routes())
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-edge-keys", vcl);
}

#[test]
fn akamai_rule() {
    let rule = Akamai::default()
        .edge_keys(["__token__"])
        .export(&edge_routes())
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-akamai", rule);
    let rule = Akamai::default()
        .rule_name("cache key for origins that aren't Rust")
        .export(&origins())
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-akamai-origins", rule);
}

#[test]
fn cloudfront_behaviors() {
    let behaviors = CloudFront::default()
        .signed_urls(true)
        .export(&edge_routes())
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-cloudfront", behaviors);
    let behaviors = CloudFront::default()
        .export(&origins())
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-cloudfront-origins", behaviors);
}

#[test]
fn fastly_dialect() {
    let routes = Routes::new()
        .route(Route::get("/api/content/recipes").query::<Page>())
        .route(Route::get("/live/{stream}/playlist.m3u8").query::<BlockingReload>())
        .route(Route::get("/items").query::<Paged<TagFilter>>())
        .route(Route::get("/media/{key}").profile(Profile::s3()));
    let vcl = Vcl::default()
        .dialect(Dialect::Fastly)
        .host("www.example.com")
        .sort_params(true)
        .export(&routes)
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-fastly", vcl);
    assert_eq!(Dialect::default(), Dialect::Vinyl);
}

#[test]
fn host_and_empty_query() {
    let vcl = Vcl::default()
        .host("API.vegify-app.example")
        .strip_empty_query(true)
        .max_url_len(2048)
        .sub_prefix("catalog")
        .export(&Routes::new().route(Route::get("/").query::<UserQuery>()))
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-host-and-empty-query", vcl);
}

/// Sorting applies to `/page`, whose keys each take one value, and skips
/// `/items`, whose `tag` is a list that can depend on order.
#[test]
fn sorted_params() {
    let routes = Routes::new()
        .route(Route::get("/page").query::<Page>())
        .route(Route::get("/items").query::<Paged<TagFilter>>());
    let vcl = Vcl::default()
        .sort_params(true)
        .export(&routes)
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-sorted-params", vcl);
}

#[test]
fn no_filtered_route() {
    let vcl = Vcl::default()
        .export(&Routes::new().route(Route::get("/raw").untouched()))
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-no-filtered-route", vcl);
}

/// Keys only a percent-encoded or `+` spelling can carry, keys holding regex
/// and VCL metacharacters, and a rename meant to break out of a comment.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
struct OddNames {
    #[serde(rename = "a.b")]
    dotted: Option<u32>,
    #[serde(rename = "filter[name]")]
    bracketed: Option<u32>,
    #[serde(rename = "x y")]
    spaced: Option<u32>,
    #[serde(rename = "café")]
    accented: Option<u32>,
    #[serde(rename = "a&b")]
    ampersand: Option<u32>,
    #[serde(rename = "p=q")]
    equals: Option<u32>,
    #[serde(rename = "100%")]
    percent: Option<u32>,
    #[serde(rename = "\"quoted\"")]
    quoted: Option<u32>,
    #[serde(rename = "has}brace${x}")]
    braced: Option<u32>,
    #[serde(rename = "line\nsub vcl_recv {")]
    injected: Option<u32>,
}

#[test]
fn odd_names() {
    let vcl = Vcl::default()
        .export(&Routes::new().route(Route::get("/odd").query::<OddNames>()))
        .expect("the route table is valid");
    insta::assert_snapshot!("vcl-odd-names", vcl);
}

/// Every fixture the walker closes over agrees with serde's own key list.
#[test]
fn closed_fixtures_agree_with_serde() {
    let routes = [
        Route::get("/page").query::<Page>(),
        Route::get("/reload").query::<BlockingReload>(),
        Route::get("/search").query::<Search>(),
        Route::get("/outer").query::<Outer>(),
        Route::get("/optional").query::<WithOptionalFlatten>(),
        Route::get("/skips").query::<Skips>(),
        Route::get("/paged").query::<Paged<TagFilter>>(),
        Route::get("/values").query::<Values>(),
        Route::get("/from").query::<PageFrom>(),
    ];
    for route in routes {
        let vcl = Vcl::default().export(&Routes::new().route(route));
        assert!(
            vcl.as_ref().is_ok_and(|vcl| vcl.contains("_route_0 {")),
            "{vcl:?}"
        );
    }
}

/// `#[specta(skip_attr = "serde")]` hides `rename_all` from Specta, the way a
/// hand-typed key list drifts from the struct serde reads.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(skip_attr = "serde")]
#[serde(rename_all = "camelCase")]
struct HiddenRename {
    cursor_name: Option<String>,
}

#[derive(Type)]
#[specta(collect = false)]
struct HandWrittenStruct {
    a: u32,
}

impl<'de> Deserialize<'de> for HandWrittenStruct {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_struct("HandWrittenStruct", &["a", "b"], AVisitor)
    }
}

#[derive(Type)]
#[specta(collect = false)]
struct HandWrittenMap {
    a: u32,
}

impl<'de> Deserialize<'de> for HandWrittenMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_map(AVisitor)
            .map(|parsed| Self { a: parsed.a })
    }
}

#[derive(Type)]
#[specta(collect = false)]
struct HandWrittenString {
    a: u32,
}

impl<'de> Deserialize<'de> for HandWrittenString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self {
            a: u32::try_from(text.len()).unwrap_or(u32::MAX),
        })
    }
}

struct AVisitor;

impl<'de> Visitor<'de> for AVisitor {
    type Value = HandWrittenStruct;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a map with `a`")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut a = 0;
        while let Some((key, value)) = map.next_entry::<String, u32>()? {
            if key == "a" {
                a = value;
            }
        }
        Ok(HandWrittenStruct { a })
    }
}

#[test]
fn errors() {
    let untouched = |path: &'static str| Routes::new().route(Route::get(path).untouched());
    let cases: Vec<(&str, Vcl, Routes)> = vec![
        ("no leading slash", Vcl::default(), untouched("api")),
        ("query in path", Vcl::default(), untouched("/a?b")),
        ("catch-all", Vcl::default(), untouched("/a/{*rest}")),
        ("colon param", Vcl::default(), untouched("/a/:id")),
        ("partial param", Vcl::default(), untouched("/a/x{id}")),
        ("bad param name", Vcl::default(), untouched("/a/{bad-name}")),
        (
            "duplicate",
            Vcl::default(),
            Routes::new()
                .route(Route::get("/users/{id}").untouched())
                .route(Route::get("/users/{name}").untouched()),
        ),
        (
            "missing query",
            Vcl::default(),
            Routes::new().route(Route::get("/a")),
        ),
        (
            "hidden rename",
            Vcl::default(),
            Routes::new().route(Route::get("/a").query::<HiddenRename>()),
        ),
        (
            "hand-written struct",
            Vcl::default(),
            Routes::new().route(Route::get("/a").query::<HandWrittenStruct>()),
        ),
        (
            "hand-written map",
            Vcl::default(),
            Routes::new().route(Route::get("/a").query::<HandWrittenMap>()),
        ),
        (
            "hand-written string",
            Vcl::default(),
            Routes::new().route(Route::get("/a").query::<HandWrittenString>()),
        ),
        (
            "sub prefix digit",
            Vcl::default().sub_prefix("1st"),
            Routes::new(),
        ),
        (
            "sub prefix dash",
            Vcl::default().sub_prefix("my-vcl"),
            Routes::new(),
        ),
        ("host space", Vcl::default().host("bad host"), Routes::new()),
        ("host empty", Vcl::default().host(""), Routes::new()),
        (
            "max url len zero",
            Vcl::default().max_url_len(0),
            Routes::new(),
        ),
        (
            "max url len huge",
            Vcl::default().max_url_len(70_000),
            Routes::new(),
        ),
        (
            "edge key encoded",
            Vcl::default().edge_keys(["to%6Ben"]),
            Routes::new(),
        ),
        (
            "edge key empty",
            Vcl::default().edge_keys([""]),
            Routes::new(),
        ),
        (
            "fastly sort",
            Vcl::default().dialect(Dialect::Fastly).sort_params(true),
            Routes::new(),
        ),
    ];
    let mut out = String::new();
    for (name, vcl, routes) in cases {
        let result = match vcl.export(&routes) {
            Ok(_) => "exported".to_string(),
            Err(error) => error.to_string(),
        };
        let _ = writeln!(out, "{name}: {result}");
    }
    let star = untouched("/files/*.jpg");
    let comma = untouched("/a/b,c");
    let long = Routes::new().route(Route::get(format!("/{}", "a".repeat(255))).untouched());
    let others = [
        ("akamai literal star", Akamai::default().export(&star)),
        (
            "akamai edge key",
            Akamai::default().edge_keys(["a b"]).export(&Routes::new()),
        ),
        (
            "cloudfront literal star",
            CloudFront::default().export(&star),
        ),
        ("cloudfront comma", CloudFront::default().export(&comma)),
        ("cloudfront too long", CloudFront::default().export(&long)),
        (
            "cloudfront edge key",
            CloudFront::default()
                .edge_keys(["a&b"])
                .export(&Routes::new()),
        ),
    ];
    for (name, result) in others {
        let result = match result {
            Ok(_) => "exported".to_string(),
            Err(error) => error.to_string(),
        };
        let _ = writeln!(out, "{name}: {result}");
    }
    insta::assert_snapshot!("vcl-errors", out);
}

#[test]
fn export_to_writes_the_file() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = dir.path().join("nested").join("specta.vcl");
    let routes = Routes::new().route(Route::get("/page").query::<Page>());
    Vcl::default()
        .export_to(&routes, &path)
        .expect("the file is written");
    let written = std::fs::read_to_string(&path).expect("the file reads back");
    assert_eq!(
        written,
        Vcl::default()
            .export(&routes)
            .expect("the route table is valid")
    );
}
