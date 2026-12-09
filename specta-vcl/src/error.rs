use std::{io, path::PathBuf};

/// Error returned by the exporters.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A route's path can't be written as the target's path pattern.
    #[error("route `{path}` can't become a path pattern for {target}: {reason}")]
    InvalidPattern {
        /// The route's path.
        path: String,
        /// The configuration being generated.
        target: &'static str,
        /// Why the path can't be written.
        reason: &'static str,
    },

    /// An edge key is not a query key a client can send unencoded.
    #[error(
        "edge key `{key}` must be a non-empty key that a client sends without percent-encoding"
    )]
    InvalidEdgeKey {
        /// The rejected key.
        key: String,
    },

    /// A route's path is not a template the exporter supports.
    #[error("route `{path}`: {reason}")]
    InvalidPath {
        /// The route's path.
        path: String,
        /// Why the path was rejected.
        reason: &'static str,
    },

    /// Two routes have the same template.
    #[error("routes `{first}` and `{second}` have the same template")]
    DuplicateRoute {
        /// The route declared first.
        first: String,
        /// The route declared second.
        second: String,
    },

    /// A route names no query type or profile and is not marked untouched.
    #[error(
        "route `{path}` names no query type or profile; add `.query::<T>()` or `.profile(..)`, or `.untouched()` if its query must reach the origin unchanged"
    )]
    MissingQuery {
        /// The route's path.
        path: String,
    },

    /// A query type's serde attributes are malformed.
    #[error("route `{path}`: the serde attributes of `{type_name}` are malformed: {source}")]
    Serde {
        /// The route's path.
        path: String,
        /// The query type.
        type_name: &'static str,
        /// The error specta-serde reported.
        source: Box<specta_serde::Error>,
    },

    /// serde reads different keys than the query type's Specta definition
    /// shows, for example because of `#[specta(skip_attr = "serde")]`, a type
    /// override or a hand-written `Deserialize`.
    #[error(
        "route `{path}`: serde reads different keys for `{type_name}` than its Specta type shows (only serde: {serde_only:?}; only Specta: {specta_only:?})"
    )]
    KeyMismatch {
        /// The route's path.
        path: String,
        /// The query type.
        type_name: &'static str,
        /// Keys serde reads that the Specta type does not show.
        serde_only: Vec<String>,
        /// Keys the Specta type shows that serde does not read.
        specta_only: Vec<String>,
    },

    /// serde deserializes a query type as something its Specta definition
    /// does not show: a map for a struct without a flattened field, or
    /// anything other than a struct.
    #[error(
        "route `{path}`: serde deserializes `{type_name}` as {serde_reads}, which its Specta type does not show"
    )]
    ShapeMismatch {
        /// The route's path.
        path: String,
        /// The query type.
        type_name: &'static str,
        /// What serde asked the deserializer for.
        serde_reads: &'static str,
    },

    /// The prefix for the generated subroutines' names is not a VCL
    /// identifier.
    #[error("`{prefix}` is not a VCL identifier: use a letter, then letters, digits or `_`")]
    InvalidSubPrefix {
        /// The rejected prefix.
        prefix: String,
    },

    /// The host to match is not a host name.
    #[error("`{host}` is not a host name: use letters, digits, `.` and `-`")]
    InvalidHost {
        /// The rejected host.
        host: String,
    },

    /// The longest URL to rewrite is out of range.
    #[error("max_url_len must be from 1 to 65535, not {max_url_len}")]
    InvalidMaxUrlLen {
        /// The rejected length.
        max_url_len: usize,
    },

    /// Failed to write generated JSON.
    #[error("failed to write JSON: {source}")]
    Json {
        /// Source serialization error.
        source: serde_json::Error,
    },

    /// Failed to create the parent directory for exported VCL.
    #[error("failed to create directory '{}': {source}", path.display())]
    CreateDir {
        /// Directory which could not be created.
        path: PathBuf,
        /// Source filesystem error.
        source: io::Error,
    },

    /// Failed to write exported VCL.
    #[error("failed to write VCL to '{}': {source}", path.display())]
    WriteFile {
        /// File which could not be written.
        path: PathBuf,
        /// Source filesystem error.
        source: io::Error,
    },
}
