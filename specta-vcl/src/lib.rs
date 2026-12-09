//! Generate VCL for [Vinyl Cache](https://vinyl-cache.org) or Varnish that keeps
//! only the query parameters a route's [Specta](specta) types read.
//!
//! A cache keys on the whole URL, so `utm_source`, `fbclid` and cache-busting
//! parameters split one response into many cache objects. Dropping them by name
//! means knowing every parameter the origin reads, and a VCL that drops one the
//! origin does read serves the wrong response. specta-vcl takes the list from
//! the type the handler deserializes, after serde's renames, aliases and
//! flattening, and generates the VCL that keeps exactly those parameters.
//!
//! # Usage
//!
//! ```rust
//! use serde::Deserialize;
//! use specta::Type;
//! use specta_vcl::{Route, Vcl};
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
//!     .export()
//!     .expect("the route table is valid");
//! assert!(vcl.contains("pageSize"));
//! ```
//!
//! Include the generated file and call its subroutine first thing in
//! `vcl_recv`:
//!
//! ```vcl
//! include "specta.vcl";
//!
//! sub vcl_recv {
//!     call specta_recv;
//! }
//! ```
//!
//! # What it guarantees
//!
//! The rewrite changes `req.url` itself, so the cache key and the request the
//! origin receives stay one string. For an origin on hyper that reads the query
//! with `serde_urlencoded` (axum's `Query`) or `serde_html_form` (axum-extra's
//! `Query`), the rewritten query deserializes to the same value as the
//! original, and the request keeps its `?`.
//!
//! A URL is left alone when the request is not a GET or HEAD, when the URL holds
//! `#` (hyper drops what follows, Vinyl does not), when it is longer than
//! [`Vcl::max_url_len`], or when its query holds a byte hyper rejects.
//!
//! A route is left alone when its type may read keys that can't be listed (a
//! flattened map or enum, a type override), when the type denies unknown
//! fields, or when it overlaps a route that is left alone. The generated file
//! lists those routes and why. The export also asks serde which keys each type
//! reads and fails if serde and the Specta type disagree.
//!
//! # What it can't check
//!
//! - Each route must name the type its handler deserializes. Add a type with
//!   [`Route::query`] for every other extractor or middleware parameter, or
//!   declare the route [`Route::untouched`] if it reads the raw query.
//! - An origin route you don't declare isn't protected from a declared template
//!   that matches the same URL.
//! - When a type gains a key, deploy the new VCL first; when it loses one,
//!   deploy the origin first. Purge and ban rules see filtered URLs, and the
//!   origin's logs no longer see the parameters the VCL drops.
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://github.com/specta-rs/specta/raw/main/.github/logo-128.png",
    html_favicon_url = "https://github.com/specta-rs/specta/raw/main/.github/logo-128.png"
)]

mod error;
mod plan;
mod probe;
mod regex;
mod render;
mod route;
mod template;
mod vcl;

pub use error::Error;
pub use route::Route;
pub use vcl::Vcl;
