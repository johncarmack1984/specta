use std::borrow::Cow;

use serde::de::DeserializeOwned;
use specta::{Type, Types, datatype::DataType};

use crate::probe::{self, Probed};

/// A GET route and the query types its handler deserializes.
///
/// HEAD requests are filtered too: axum's `get()` serves them, and Vinyl
/// stores GET and HEAD under one cache object.
#[derive(Debug, Clone)]
pub struct Route {
    pub(crate) path: Cow<'static, str>,
    pub(crate) queries: Vec<QueryType>,
    pub(crate) untouched: bool,
}

/// A query type, captured as the functions the export calls.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueryType {
    pub(crate) type_name: &'static str,
    pub(crate) definition: fn(&mut Types) -> DataType,
    pub(crate) probe: fn() -> Probed,
}

impl Route {
    /// A GET route at `path`, an axum-style template such as
    /// `/live/{stream}/playlist.m3u8`.
    ///
    /// A `{name}` parameter must fill its segment. Catch-all `{*name}`
    /// segments, `:name` parameters and paths holding `?`, `#` or `&` are
    /// rejected by [`Vcl::export`](crate::Vcl::export).
    pub fn get(path: impl Into<Cow<'static, str>>) -> Self {
        Self {
            path: path.into(),
            queries: Vec::new(),
            untouched: false,
        }
    }

    /// Adds a type the route's handler deserializes from the query string,
    /// such as the `T` of axum's `Query<T>`.
    ///
    /// The route keeps every key serde reads for `T`. Call it once per
    /// extractor when a handler has several, and once more for any parameter
    /// middleware reads, so the route keeps the union.
    ///
    /// It must be the type the handler actually deserializes: the generated
    /// VCL drops every parameter `T` does not read.
    pub fn query<T: Type + DeserializeOwned>(mut self) -> Self {
        self.queries.push(QueryType {
            type_name: std::any::type_name::<T>(),
            definition: T::definition,
            probe: probe::probe::<T>,
        });
        self
    }

    /// Leaves the route's query exactly as the client sent it.
    ///
    /// Declare a route this way when its handler reads the raw query, so a
    /// filtered route whose template could match the same URL stays
    /// untouched too.
    pub fn untouched(mut self) -> Self {
        self.untouched = true;
        self
    }
}
