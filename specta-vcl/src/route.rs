use std::borrow::Cow;

use serde::de::DeserializeOwned;
use specta::{Type, Types, datatype::DataType};

use crate::{
    Profile,
    probe::{self, Probed},
};

/// The route table every renderer works from: each GET route and the
/// origins whose reads decide its kept query keys.
///
/// Build it once and pass it to [`Vcl`](crate::Vcl),
/// [`Akamai`](crate::Akamai) and [`CloudFront`](crate::CloudFront).
#[derive(Debug, Clone, Default)]
pub struct Routes {
    pub(crate) routes: Vec<Route>,
}

impl Routes {
    /// An empty route table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a route.
    pub fn route(mut self, route: Route) -> Self {
        self.routes.push(route);
        self
    }
}

/// A GET route and the origins whose reads decide its kept query keys.
///
/// HEAD requests are filtered too: axum's `get()` serves them, Vinyl stores
/// GET and HEAD under one cache object, and Fastly does the same.
#[derive(Debug, Clone)]
pub struct Route {
    pub(crate) path: Cow<'static, str>,
    pub(crate) profiles: Vec<Profile>,
    pub(crate) untouched: bool,
}

/// A query type, captured as the functions the export calls.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueryType {
    pub(crate) type_name: &'static str,
    pub(crate) definition: fn(&mut Types) -> DataType,
    pub(crate) probe: fn() -> Probed,
}

impl QueryType {
    pub(crate) fn of<T: Type + DeserializeOwned>() -> Self {
        Self {
            type_name: std::any::type_name::<T>(),
            definition: T::definition,
            probe: probe::probe::<T>,
        }
    }
}

impl Route {
    /// A GET route at `path`, an axum-style template such as
    /// `/live/{stream}/playlist.m3u8`.
    ///
    /// A `{name}` parameter must fill its segment. Catch-all `{*name}`
    /// segments, `:name` parameters and paths holding `?`, `#` or `&` are
    /// rejected at export.
    pub fn get(path: impl Into<Cow<'static, str>>) -> Self {
        Self {
            path: path.into(),
            profiles: Vec::new(),
            untouched: false,
        }
    }

    /// Adds a type the route's handler deserializes from the query string,
    /// such as the `T` of axum's `Query<T>`. Shorthand for
    /// `.profile(Profile::of::<T>())`.
    ///
    /// The route keeps every key serde reads for `T`. Call it once per
    /// extractor when a handler has several, and once more for any parameter
    /// middleware reads, so the route keeps the union.
    ///
    /// It must be the type the handler actually deserializes: the generated
    /// configuration drops every parameter `T` does not read.
    pub fn query<T: Type + DeserializeOwned>(self) -> Self {
        self.profile(Profile::of::<T>())
    }

    /// Adds an origin whose reads the route must keep, such as
    /// [`Profile::s3`] or a shield that reads parameters of its own.
    /// A route with several profiles keeps the union of their keys.
    pub fn profile(mut self, profile: Profile) -> Self {
        self.profiles.push(profile);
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
