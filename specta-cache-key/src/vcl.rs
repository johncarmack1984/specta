use std::{borrow::Cow, collections::BTreeSet, fs, path::Path};

use crate::{Dialect, Error, Routes, plan, regex, render};

/// Builds the VCL that keeps only the query parameters each route's origins
/// read, for Vinyl Cache, Varnish or Fastly.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Vcl {
    dialect: Dialect,
    edge_keys: BTreeSet<String>,
    host: Option<String>,
    max_url_len: usize,
    strip_empty_query: bool,
    sort_params: bool,
    sub_prefix: Cow<'static, str>,
    header: Option<Cow<'static, str>>,
}

impl Default for Vcl {
    fn default() -> Self {
        Self {
            dialect: Dialect::Vinyl,
            edge_keys: BTreeSet::new(),
            host: None,
            max_url_len: 4096,
            strip_empty_query: false,
            sort_params: false,
            sub_prefix: Cow::Borrowed("specta"),
            header: None,
        }
    }
}

impl Vcl {
    /// The default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Generates `dialect`. The default is [`Dialect::Vinyl`].
    pub fn dialect(mut self, dialect: Dialect) -> Self {
        self.dialect = dialect;
        self
    }

    /// Query parameters the edge reads and then removes, such as a token its
    /// own VCL checks in `vcl_recv`.
    ///
    /// The generated VCL drops them from every URL it rewrites, on every
    /// route, even one whose origin profile lists them, since the edge
    /// consumes them before an origin could. Call the generated subroutine
    /// after the code that reads them: at the top of `vcl_hash`, that is
    /// every line of `vcl_recv`.
    pub fn edge_keys(mut self, keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.edge_keys.extend(keys.into_iter().map(Into::into));
        self
    }

    /// Rewrites URLs only for requests to `host`, matched case-insensitively
    /// with or without a port.
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.host = Some(host.into());
        self
    }

    /// Leaves URLs longer than `max_url_len` bytes alone. The default is 4096.
    ///
    /// Each rewrite copies the URL into Vinyl's per-request workspace, and
    /// running out of workspace fails the request, so the bound keeps the
    /// rewrite within budget.
    pub fn max_url_len(mut self, max_url_len: usize) -> Self {
        self.max_url_len = max_url_len;
        self
    }

    /// Also removes a `?` that ends up with nothing after it. Off by default.
    ///
    /// Keep it off when a handler tells an absent query from an empty one,
    /// as axum-extra's `OptionalQuery` does.
    pub fn strip_empty_query(mut self, strip: bool) -> Self {
        self.strip_empty_query = strip;
        self
    }

    /// Sorts each route's kept parameters, so URLs that list the same
    /// parameters in another order share a cache object. Off by default.
    ///
    /// Only a route whose every key takes a single value is sorted, since a
    /// list filled from repeated keys, or a value of unknown shape, can depend
    /// on order. A query that deserializes still gives the same value, but a
    /// query with more than one invalid parameter can get a different error
    /// message, because serde reports the first one it reads.
    ///
    /// Vinyl and Varnish sort with `std.querysort`, which may order a
    /// parameter that is a prefix of another (`a=1`, `a=12`) either way, which
    /// costs only hit rate. Sorting needs a pointer per parameter in Vinyl's
    /// workspace; lower [`max_url_len`](Self::max_url_len) if you shrink
    /// `workspace_client`.
    ///
    /// Fastly sorts with `querystring.sort`, which Fastly documents as keeping
    /// every parameter, duplicate keys included, and leaving a URL with 32 or
    /// more parameters unsorted. Its handling of percent-encoding isn't
    /// documented, so the generated VCL sorts only a query with no `%` or
    /// `+` in it.
    pub fn sort_params(mut self, sort: bool) -> Self {
        self.sort_params = sort;
        self
    }

    /// Names the generated subroutines `{prefix}_filter` and
    /// `{prefix}_route_N`. The default prefix is `specta`.
    pub fn sub_prefix(mut self, prefix: impl Into<Cow<'static, str>>) -> Self {
        self.sub_prefix = prefix.into();
        self
    }

    /// Adds comment lines at the top of the generated file.
    pub fn header(mut self, header: impl Into<Cow<'static, str>>) -> Self {
        self.header = Some(header.into());
        self
    }

    /// Generates the VCL for `routes`.
    pub fn export(&self, routes: &Routes) -> Result<String, Error> {
        self.validate()?;
        // The VCL tests each route's own template, and a URL two templates
        // both match goes to whichever branch comes first.
        let plans = plan::resolve(
            plan::plan(routes)?,
            |mine, other| mine.overlaps(other),
            &self.edge_keys,
        );
        Ok(render::render(
            &render::Settings {
                dialect: self.dialect,
                sub_prefix: &self.sub_prefix,
                host: self.host.as_deref(),
                max_url_len: self.max_url_len,
                strip_empty_query: self.strip_empty_query,
                sort_params: self.sort_params,
                header: self.header.as_deref(),
                edge_keys: &self.edge_keys,
            },
            &plans,
        ))
    }

    /// Generates the VCL for `routes` and writes it to `path`, creating its
    /// directory.
    pub fn export_to(&self, routes: &Routes, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref();
        let text = self.export(routes)?;
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|source| Error::CreateDir {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        fs::write(path, text).map_err(|source| Error::WriteFile {
            path: path.to_path_buf(),
            source,
        })
    }

    fn validate(&self) -> Result<(), Error> {
        let mut prefix = self.sub_prefix.bytes();
        let identifier = prefix.next().is_some_and(|byte| byte.is_ascii_alphabetic())
            && prefix.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if !identifier {
            return Err(Error::InvalidSubPrefix {
                prefix: self.sub_prefix.to_string(),
            });
        }
        if let Some(host) = &self.host
            && (host.is_empty()
                || !host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-'))
        {
            return Err(Error::InvalidHost { host: host.clone() });
        }
        if !(1..=65535).contains(&self.max_url_len) {
            return Err(Error::InvalidMaxUrlLen {
                max_url_len: self.max_url_len,
            });
        }
        validate_edge_keys(&self.edge_keys)?;
        Ok(())
    }
}

/// Checks that every edge key is one a client sends as it is, so the
/// generated patterns can name it.
pub(crate) fn validate_edge_keys(keys: &BTreeSet<String>) -> Result<(), Error> {
    match keys
        .iter()
        .find(|key| key.is_empty() || !key.bytes().all(regex::is_raw_key_byte))
    {
        Some(key) => Err(Error::InvalidEdgeKey { key: key.clone() }),
        None => Ok(()),
    }
}
