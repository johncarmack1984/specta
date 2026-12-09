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

    /// The template as a path pattern in the syntax CloudFront and Akamai
    /// share, with each parameter as `*`. Their `*` matches any run of
    /// characters, `/` included, so the pattern matches more paths than the
    /// template does.
    pub(crate) fn glob(&self) -> Result<String, &'static str> {
        let mut out = String::new();
        for segment in &self.segments {
            out.push('/');
            match segment {
                Segment::Literal(text) if text.contains('*') => {
                    return Err("a path pattern can't hold a literal `*`");
                }
                Segment::Literal(text) => out.push_str(text),
                Segment::Param => out.push('*'),
            }
        }
        Ok(out)
    }

    /// How many bytes of the template's [`glob`](Self::glob) are literal: a
    /// rough measure of how specific the pattern is, for ordering patterns
    /// where the first or last match wins.
    pub(crate) fn glob_literal_len(&self) -> usize {
        self.segments
            .iter()
            .map(|segment| match segment {
                Segment::Literal(text) => 1 + text.len(),
                Segment::Param => 1,
            })
            .sum()
    }

    /// Whether some path matches both this template's [`glob`](Self::glob)
    /// and `other` itself.
    pub(crate) fn glob_overlaps(&self, other: &Self) -> bool {
        let glob: Vec<GlobToken> = self
            .segments
            .iter()
            .flat_map(|segment| {
                let tokens: Vec<GlobToken> = match segment {
                    Segment::Literal(text) => text.bytes().map(GlobToken::Byte).collect(),
                    Segment::Param => vec![GlobToken::Star],
                };
                std::iter::once(GlobToken::Byte(b'/')).chain(tokens)
            })
            .collect();
        let path: Vec<PathToken> = other
            .segments
            .iter()
            .flat_map(|segment| {
                let tokens: Vec<PathToken> = match segment {
                    Segment::Literal(text) => text.bytes().map(PathToken::Byte).collect(),
                    Segment::Param => vec![PathToken::ParamFirst, PathToken::ParamRest],
                };
                std::iter::once(PathToken::Byte(b'/')).chain(tokens)
            })
            .collect();
        intersects(&glob, &path)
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

/// One step of a path pattern.
#[derive(Debug, Clone, Copy)]
enum GlobToken {
    Byte(u8),
    /// Any run of bytes, `/` included.
    Star,
}

/// One step of a template, with a parameter split into its first byte and
/// the rest, since it matches one or more bytes other than `/`.
#[derive(Debug, Clone, Copy)]
enum PathToken {
    Byte(u8),
    ParamFirst,
    ParamRest,
}

/// Whether some string matches both `glob` and `path`.
///
/// `common[i][j]` says whether `glob[i..]` and `path[j..]` match a common
/// string, filled from the ends, since each step consumes a token from one
/// side or both.
fn intersects(glob: &[GlobToken], path: &[PathToken]) -> bool {
    let mut common = vec![vec![false; path.len() + 1]; glob.len() + 1];
    for i in (0..=glob.len()).rev() {
        for j in (0..=path.len()).rev() {
            let at = |i: usize, j: usize| {
                common
                    .get(i)
                    .and_then(|row: &Vec<bool>| row.get(j))
                    .copied()
                    .unwrap_or(false)
            };
            let value = match (glob.get(i), path.get(j)) {
                (None, None) => true,
                (None, Some(PathToken::ParamRest)) => at(i, j + 1),
                (None, Some(_)) | (Some(GlobToken::Byte(_)), None) => false,
                (Some(GlobToken::Star), None) => at(i + 1, j),
                // The star ends here, or takes the next byte the path makes.
                (Some(GlobToken::Star), Some(_)) => at(i + 1, j) || at(i, j + 1),
                (Some(GlobToken::Byte(a)), Some(PathToken::Byte(b))) => a == b && at(i + 1, j + 1),
                (Some(GlobToken::Byte(byte)), Some(PathToken::ParamFirst)) => {
                    *byte != b'/' && at(i + 1, j + 1)
                }
                (Some(GlobToken::Byte(byte)), Some(PathToken::ParamRest)) => {
                    at(i, j + 1) || (*byte != b'/' && at(i + 1, j))
                }
            };
            if let Some(cell) = common.get_mut(i).and_then(|row| row.get_mut(j)) {
                *cell = value;
            }
        }
    }
    common
        .first()
        .and_then(|row| row.first())
        .copied()
        .unwrap_or(false)
}
