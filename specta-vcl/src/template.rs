//! Route path templates such as `/live/{stream}/playlist.m3u8`.

use crate::regex;

/// One `/`-separated segment of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    /// Text the path must hold exactly.
    Literal(String),
    /// A `{name}` parameter: one non-empty segment.
    Param,
}

/// A parsed route path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Template {
    segments: Vec<Segment>,
}

impl Template {
    /// Parses an axum-style path, returning why it was rejected.
    pub(crate) fn parse(path: &str) -> Result<Self, &'static str> {
        let Some(rest) = path.strip_prefix('/') else {
            return Err("a path must start with `/`");
        };
        if path.contains(['?', '#', '&']) {
            return Err("a path cannot hold `?`, `#` or `&`");
        }
        if path.bytes().any(|byte| byte <= b' ' || byte == 0x7f) {
            return Err("a path cannot hold spaces or control characters");
        }

        let mut segments = Vec::new();
        for segment in rest.split('/') {
            if let Some(inner) = segment.strip_prefix('{') {
                let Some(name) = inner.strip_suffix('}') else {
                    return Err("a `{` must close at the end of its segment");
                };
                if name.starts_with('*') {
                    return Err("catch-all `{*name}` segments are not supported");
                }
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    return Err("a parameter name must be letters, digits or `_`");
                }
                segments.push(Segment::Param);
            } else if segment.contains(['{', '}']) {
                return Err("a parameter must fill its whole segment");
            } else if segment.starts_with(':') {
                return Err("write parameters as `{name}`, not `:name`");
            } else {
                segments.push(Segment::Literal(segment.to_string()));
            }
        }
        Ok(Self { segments })
    }

    /// Whether some URL path matches both templates.
    pub(crate) fn overlaps(&self, other: &Self) -> bool {
        self.segments.len() == other.segments.len()
            && self
                .segments
                .iter()
                .zip(&other.segments)
                .all(|pair| match pair {
                    (Segment::Literal(a), Segment::Literal(b)) => a == b,
                    (Segment::Param, Segment::Literal(literal))
                    | (Segment::Literal(literal), Segment::Param) => !literal.is_empty(),
                    (Segment::Param, Segment::Param) => true,
                })
    }

    /// The order axum's router tries routes in: at the first segment where
    /// two templates differ, a literal comes before a parameter.
    pub(crate) fn precedence(&self) -> Vec<bool> {
        self.segments
            .iter()
            .map(|segment| matches!(segment, Segment::Param))
            .collect()
    }

    /// Matches a URL whose path fits the template and that has a query.
    ///
    /// A parameter matches one segment without `/`, `?`, `&` or `#`, so the
    /// part of a matched URL before its first `?` never holds `&` and the
    /// filter's first match is the query's own `?`.
    pub(crate) fn pattern(&self) -> String {
        let segments = self
            .segments
            .iter()
            .map(|segment| match segment {
                Segment::Literal(text) => regex::escape(text),
                Segment::Param => "[^/?&#]+".to_string(),
            })
            .collect::<Vec<_>>()
            .join("/");
        format!(r"^/{segments}\?")
    }
}
