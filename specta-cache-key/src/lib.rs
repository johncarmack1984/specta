//! Generate the cache key configuration that keeps only the query parameters
//! each route's origins read, for [Vinyl Cache](https://vinyl-cache.org),
//! Varnish, Fastly, Akamai and CloudFront.
//!
//! A cache keys on the whole URL, so `utm_source`, `fbclid` and cache-busting
//! parameters split one response into many cache objects. Dropping them by name
//! means knowing every parameter the origin reads, and a configuration that
//! drops one the origin does read serves the wrong response. specta-cache-key takes
//! the list from a [`Profile`] of each origin: the type a Rust handler
//! deserializes, after serde's renames, aliases and flattening, or the
//! documented behavior of an origin Specta can't see, such as an S3 bucket or a
//! CloudFront distribution. One [`Routes`] table then renders as VCL for Vinyl,
//! Varnish or Fastly ([`Vcl`]), as an Akamai Property Manager rule
//! ([`Akamai`]), or as CloudFront cache policy settings ([`CloudFront`]).
//!
//! # Usage
//!
//! ```rust
//! use serde::Deserialize;
//! use specta::Type;
//! use specta_cache_key::{Akamai, CloudFront, Dialect, Profile, Route, Routes, Vcl};
//!
//! #[derive(Type, Deserialize)]
//! #[serde(rename_all = "camelCase")]
//! struct Page {
//!     cursor: Option<String>,
//!     page_size: Option<u32>,
//! }
//!
//! let routes = Routes::new()
//!     .route(Route::get("/api/items").query::<Page>())
//!     .route(Route::get("/media/{key}").profile(Profile::s3()));
//!
//! let vcl = Vcl::default().export(&routes).expect("the route table is valid");
//! assert!(vcl.contains("pageSize"));
//!
//! let fastly = Vcl::default()
//!     .dialect(Dialect::Fastly)
//!     .edge_keys(["token"])
//!     .export(&routes)
//!     .expect("the route table is valid");
//! assert!(fastly.contains("init snippet"));
//!
//! let akamai = Akamai::default().export(&routes).expect("the route table is valid");
//! assert!(akamai.contains("cacheKeyQueryParams"));
//!
//! let cloudfront = CloudFront::default().export(&routes).expect("the route table is valid");
//! assert!(cloudfront.contains("QueryStringsConfig"));
//! ```
//!
//! For Vinyl or Varnish, include the generated file and call its subroutine
//! first thing in `vcl_hash`:
//!
//! ```vcl
//! include "specta.vcl";
//!
//! sub vcl_hash {
//!     call specta_filter;
//! }
//! ```
//!
//! For Fastly, put the generated subroutines in an init snippet, and call
//! `specta_filter` at the top of `vcl_hash`, before `set req.hash += req.url;`,
//! or from a recv snippet that runs after every snippet reading the parameters
//! it drops.
//!
//! # The order of events at the edge
//!
//! The filter runs after `vcl_recv`, where the cache key is built, so edge code
//! such as a token check or a rewrite sees the URL as the client sent it. Vinyl
//! calls `vcl_hash` after `vcl_recv` whatever it returns. A parameter the edge
//! reads and then removes, such as that token, belongs in
//! [`Vcl::edge_keys`]: the filter drops it from every URL it rewrites, so it
//! fragments no cache key and reaches no origin, even when an origin's profile
//! lists it. [`Akamai::edge_keys`] and [`CloudFront::edge_keys`] do the same
//! for those edges, and [`CloudFront::signed_urls`] covers the parameters of a
//! CloudFront signed URL.
//!
//! The VCL rewrites `req.url` itself, so the cache key and the request the
//! origin receives stay one string. A parameter that reached the origin without
//! being in the cache key would let one client's request decide the response
//! cached for others, the web cache poisoning pattern; with one string, a
//! parameter a profile misses is dropped for every client alike. CloudFront
//! keeps that property when its origin request policy forwards no query
//! strings. Akamai forwards the whole query whatever the cache key holds, so
//! there the key must cover everything an origin might read, and the rule falls
//! back to the whole query whenever it can't rule that out.
//!
//! # What it guarantees
//!
//! For an origin on hyper that reads the query with `serde_urlencoded` (axum's
//! `Query`) or `serde_html_form` (axum-extra's `Query`), the rewritten query
//! deserializes to the same value as the original, and the VCL keeps the `?`.
//! For an origin that checks a signature over the query, such as an S3
//! presigned URL or a CloudFront signed URL, the URL is left alone whenever a
//! signature may be present.
//!
//! The VCL leaves a URL alone when the request is not a GET or HEAD, when the
//! URL holds `#` (hyper drops what follows, Vinyl does not), when it is longer
//! than [`Vcl::max_url_len`], or when its query holds a byte hyper rejects.
//!
//! A route is left untouched when one of its origins may read keys that can't
//! be listed (a flattened map or enum, a type override, a CloudFront policy that
//! forwards every query string), when a type denies unknown fields, or when it
//! can get URLs meant for a route that is left untouched. The output lists
//! those routes and why. The export also asks serde which keys each type reads
//! and fails if serde and the Specta type disagree.
//!
//! # What it can't check
//!
//! - Each route must name what its origin reads: the type its handler
//!   deserializes, with a [`Route::query`] for every other extractor or
//!   middleware parameter, or a [`Profile`] for an origin that isn't Rust.
//!   Declare a route [`Route::untouched`] if it reads the raw query.
//! - A shield in the path that reads parameters of its own, such as an image
//!   resizer's `width`, needs those keys added with [`Profile::keys`]. A cache in
//!   the path that reads none needs nothing: the filter gives the same URL when
//!   it runs again.
//! - A profile of an origin that isn't Rust is as complete as its source. The S3
//!   profile lists the parameters in the AWS SDKs' S3 model, so a parameter S3
//!   adds later needs adding with [`Profile::keys`] until the profile has it.
//! - The Fastly output is tested in falco, an open-source model of Fastly's
//!   VCL, and not on Fastly itself. The Akamai and CloudFront output is checked
//!   against their published schemas and documented behavior, not on their
//!   networks.
//! - Akamai's and CloudFront's path patterns match across `/`, so a route there
//!   applies to deeper paths than its template, and keeps the keys of every
//!   declared route those paths can reach.
//! - CloudFront doesn't document whether its allowlist decodes names, so a
//!   client that percent-encodes a plain key (`%63ursor` for `cursor`) may lose
//!   it there. Akamai and CloudFront build a cache key from the parameters
//!   alone, so a handler that tells an absent query from an empty one, as
//!   axum-extra's `OptionalQuery` does, needs the VCL.
//! - An origin route you don't declare isn't protected from a declared template
//!   that matches the same URL.
//! - When an origin gains a key, deploy the new configuration first; when it
//!   loses one, deploy the origin first. Purge and ban rules see filtered URLs,
//!   and the origin's logs no longer see the parameters the VCL drops.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://github.com/specta-rs/specta/raw/main/.github/logo-128.png",
    html_favicon_url = "https://github.com/specta-rs/specta/raw/main/.github/logo-128.png"
)]

mod akamai;
mod cloudfront;
mod dialect;
mod error;
mod plan;
mod probe;
mod profile;
mod regex;
mod render;
mod route;
mod template;
mod vcl;

pub use akamai::Akamai;
pub use cloudfront::CloudFront;
pub use dialect::Dialect;
pub use error::Error;
pub use profile::{CloudFrontQueryStrings, Profile};
pub use route::{Route, Routes};
pub use vcl::Vcl;
