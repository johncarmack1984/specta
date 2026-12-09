use std::{borrow::Cow, fs, path::Path};

use crate::{Error, Route, plan, render};

/// Builds the VCL that keeps only the query parameters each route reads.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Vcl {
    routes: Vec<Route>,
    host: Option<String>,
    max_url_len: usize,
    strip_empty_query: bool,
    sub_prefix: Cow<'static, str>,
    header: Option<Cow<'static, str>>,
}

impl Default for Vcl {
    fn default() -> Self {
        Self {
            routes: Vec::new(),
            host: None,
            max_url_len: 4096,
            strip_empty_query: false,
            sub_prefix: Cow::Borrowed("specta"),
            header: None,
        }
    }
}

impl Vcl {
    /// An empty route table with the default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a route.
    pub fn route(mut self, route: Route) -> Self {
        self.routes.push(route);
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

    /// Names the generated subroutines `{prefix}_recv` and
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

    /// Generates the VCL.
    pub fn export(&self) -> Result<String, Error> {
        self.validate()?;
        let plans = plan::plan(&self.routes)?;
        Ok(render::render(
            &render::Settings {
                sub_prefix: &self.sub_prefix,
                host: self.host.as_deref(),
                max_url_len: self.max_url_len,
                strip_empty_query: self.strip_empty_query,
                header: self.header.as_deref(),
            },
            &plans,
        ))
    }

    /// Generates the VCL and writes it to `path`, creating its directory.
    pub fn export_to(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref();
        let text = self.export()?;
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
        Ok(())
    }
}
