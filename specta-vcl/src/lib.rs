//! Generate VCL for [Vinyl Cache](https://vinyl-cache.org), Varnish or Fastly
//! that keeps only the query parameters each route's origins read.
//!
//! A cache keys on the whole URL, so `utm_source`, `fbclid` and cache-busting
//! parameters split one response into many cache objects. Dropping them by name
//! means knowing every parameter the origin reads, and a VCL that drops one the
//! origin does read serves the wrong response. specta-vcl takes the list from a
//! [`Profile`] of each origin: the type a Rust handler deserializes, after
//! serde's renames, aliases and flattening, or the documented behavior of an
//! origin Specta can't see, such as an S3 bucket or a CloudFront distribution.
//! It then generates the VCL that keeps exactly those parameters.
//!
//! # Usage
//!
//! ```rust
//! use serde::Deserialize;
//! use specta::Type;
//! use specta_vcl::{Dialect, Profile, Route, Vcl};
//!
//! #[derive(Type, Deserialize)]
//! #[serde(rename_all = "camelCase")]
//! struct Page {
//!     cursor: Option<String>,
//!     page_size: Option<u32>,
//! }
//!
//! let vcl = Vcl::default()
//!     .route(Route::get("/api/items").query::<Page>())
//!     .route(Route::get("/media/{key}").profile(Profile::s3()))
//!     .export()
//!     .expect("the route table is valid");
//! assert!(vcl.contains("pageSize"));
//!
//! let fastly = Vcl::default()
//!     .dialect(Dialect::Fastly)
//!     .route(Route::get("/api/items").query::<Page>())
//!     .export()
//!     .expect("the route table is valid");
//! assert!(fastly.contains("init snippet"));
//! ```
//!
//! For Vinyl or Varnish, include the generated file and call its subroutine
//! first thing in `vcl_recv`:
//!
//! ```vcl
//! include "specta.vcl";
//!
//! sub vcl_recv {
//!     call specta_recv;
//! }
//! ```
//!
//! For Fastly, put the generated subroutines in an init snippet and
//! `call specta_recv;` in a recv snippet.
//!
//! # What it guarantees
//!
//! The rewrite changes `req.url` itself, so the cache key and the request the
//! origin receives stay one string, and the origin reads the same query it
//! would have read without the rewrite. For an origin on hyper that reads the
//! query with `serde_urlencoded` (axum's `Query`) or `serde_html_form`
//! (axum-extra's `Query`), the rewritten query deserializes to the same value
//! as the original, and the request keeps its `?`. For an origin that checks a
//! signature over the query, such as an S3 presigned URL or a CloudFront signed
//! URL, the URL is left alone whenever a signature may be present.
//!
//! A URL is left alone when the request is not a GET or HEAD, when the URL holds
//! `#` (hyper drops what follows, Vinyl does not), when it is longer than
//! [`Vcl::max_url_len`], or when its query holds a byte hyper rejects.
//!
//! A route is left alone when one of its origins may read keys that can't be
//! listed (a flattened map or enum, a type override, a CloudFront policy that
//! forwards every query string), when a type denies unknown fields, or when it
//! overlaps a route that is left alone. The generated file lists those routes
//! and why. The export also asks serde which keys each type reads and fails if
//! serde and the Specta type disagree.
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
//!   VCL, and not on Fastly itself.
//! - An origin route you don't declare isn't protected from a declared template
//!   that matches the same URL.
//! - When an origin gains a key, deploy the new VCL first; when it loses one,
//!   deploy the origin first. Purge and ban rules see filtered URLs, and the
//!   origin's logs no longer see the parameters the VCL drops.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://github.com/specta-rs/specta/raw/main/.github/logo-128.png",
    html_favicon_url = "https://github.com/specta-rs/specta/raw/main/.github/logo-128.png"
)]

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

pub use dialect::Dialect;
pub use error::Error;
pub use profile::{CloudFrontQueryStrings, Profile};
pub use route::Route;
pub use vcl::Vcl;
