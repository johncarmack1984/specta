//! What an origin reads from a request's query string.

use std::{borrow::Cow, collections::BTreeSet};

use serde::de::DeserializeOwned;
use specta::Type;

use crate::route::QueryType;

/// What an origin reads from a request's query string, which decides the keys
/// a route keeps.
///
/// [`Profile::of`] takes the keys from the type a Rust handler deserializes,
/// and is exact. The other constructors describe origins Specta can't see,
/// from their documented behavior.
#[derive(Debug, Clone)]
pub struct Profile {
    pub(crate) name: Cow<'static, str>,
    pub(crate) reads: Reads,
    pub(crate) single_valued: bool,
    pub(crate) ignore_case: bool,
    pub(crate) passthrough: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Reads {
    /// The keys serde reads for a type, worked out at export.
    Type(QueryType),
    /// Exactly these keys.
    Keys(BTreeSet<String>),
    /// Any key, for this reason.
    Everything(Cow<'static, str>),
}

/// The query strings a CloudFront cache policy or origin request policy
/// forwards to the origin.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloudFrontQueryStrings {
    /// None: CloudFront ignores the query string.
    None,
    /// Every query string.
    All,
    /// Only these query strings.
    Allowlist(Vec<String>),
    /// Every query string but these.
    AllExcept(Vec<String>),
}

/// Every query parameter S3's API names, from the S3 model botocore ships in
/// AWS CLI 2.43.4, with MinIO's additions. A GET to an object path that
/// carries one may be another operation (`?annotation`, `?part`) or an error,
/// so the route keeps them all.
const S3_KEYS: &[&str] = &[
    "abac",
    "accelerate",
    "acl",
    "analytics",
    "annotation",
    "annotation-prefix",
    "annotationName",
    "attributes",
    "bucket-region",
    "continuation-token",
    "cors",
    "default-storage-class",
    "delete",
    "delimiter",
    "encoding-type",
    "encryption",
    "fetch-owner",
    "id",
    "intelligent-tiering",
    "inventory",
    "key-marker",
    "legal-hold",
    "lifecycle",
    "list-type",
    "location",
    "logging",
    "marker",
    "max-annotation-results",
    "max-buckets",
    "max-directory-buckets",
    "max-keys",
    "max-parts",
    "max-uploads",
    "metadataAnnotationTable",
    "metadataConfiguration",
    "metadataInventoryTable",
    "metadataJournalTable",
    "metadataTable",
    "metrics",
    "notification",
    "object-lock",
    "ownershipControls",
    "part",
    "part-number-marker",
    "partNumber",
    "policy",
    "policyStatus",
    "prefix",
    "publicAccessBlock",
    "renameObject",
    "replication",
    "requestPayment",
    "response-cache-control",
    "response-content-disposition",
    "response-content-encoding",
    "response-content-language",
    "response-content-type",
    "response-expires",
    "restore",
    "retention",
    "select",
    "select-type",
    "session",
    "start-after",
    "tagging",
    "torrent",
    "upload-id-marker",
    "uploadId",
    "uploads",
    "version-id-marker",
    "versionId",
    "versioning",
    "versions",
    "website",
    // MinIO's additions.
    "events",
    "lambdaArn",
    "replication-check",
    "replication-metrics",
    "replication-reset",
    "replication-reset-status",
    // The operation name the AWS SDKs add.
    "x-id",
];

/// The parameters of an S3 presigned URL, SigV4 and SigV2. The signature
/// covers the whole query, so any of them leaves the URL alone.
const S3_PRESIGNED_KEYS: &[&str] = &[
    "X-Amz-Algorithm",
    "X-Amz-Credential",
    "X-Amz-Date",
    "X-Amz-Expires",
    "X-Amz-SignedHeaders",
    "X-Amz-Signature",
    "X-Amz-Security-Token",
    "AWSAccessKeyId",
    "Signature",
    "Expires",
];

/// Parameters of a CloudFront signed URL, canned or custom policy.
const CLOUDFRONT_SIGNATURE_KEYS: &[&str] = &["Expires", "Signature", "Key-Pair-Id", "Policy"];

impl Profile {
    /// The keys serde reads for `T`, the type a Rust handler deserializes from
    /// the query string, such as the `T` of axum's `Query<T>`.
    pub fn of<T: Type + DeserializeOwned>() -> Self {
        Self {
            name: Cow::Borrowed(std::any::type_name::<T>()),
            reads: Reads::Type(QueryType::of::<T>()),
            single_valued: true,
            ignore_case: false,
            passthrough: BTreeSet::new(),
        }
    }

    /// An origin, called `name` in the generated comments, that reads exactly
    /// `keys`.
    pub fn keys(
        name: impl Into<Cow<'static, str>>,
        keys: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            reads: Reads::Keys(keys.into_iter().map(Into::into).collect()),
            single_valued: false,
            ignore_case: false,
            passthrough: BTreeSet::new(),
        }
    }

    /// An origin that may read any key, for `reason`. A route with this
    /// profile is left untouched.
    pub fn everything(
        name: impl Into<Cow<'static, str>>,
        reason: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self {
            name: name.into(),
            reads: Reads::Everything(reason.into()),
            single_valued: false,
            ignore_case: false,
            passthrough: BTreeSet::new(),
        }
    }

    /// Amazon S3, or a store that speaks its API such as MinIO: a bucket and
    /// its objects, fetched with GET or HEAD.
    ///
    /// The route keeps every query parameter S3's API names, matched without
    /// regard to case, and is left alone whenever the query may carry a
    /// presigned URL's parameters, since the signature covers the whole query.
    /// It is never sorted, because S3 doesn't document which of two repeated
    /// parameters it reads. The list comes from the S3 model in the AWS SDKs
    /// as of AWS CLI 2.43.4; a parameter S3 adds later needs adding with
    /// another profile, such as [`Profile::keys`], until this one has it.
    pub fn s3() -> Self {
        Self::keys(
            "Amazon S3",
            S3_KEYS.iter().chain(S3_PRESIGNED_KEYS).copied(),
        )
        .ignore_case(true)
        .passthrough_if_present(S3_PRESIGNED_KEYS.iter().copied())
    }

    /// A CloudFront distribution that forwards query strings to its origin by
    /// `cache_policy` and `origin_request_policy`, with or without signed
    /// URLs.
    ///
    /// CloudFront forwards the query strings either policy names, so the route
    /// keeps those. A policy that forwards every query string, or every one
    /// but some, leaves the route untouched, since the origin behind it may
    /// read any of them. With `signed_urls`, the route is left alone whenever
    /// the query may carry a signature, because CloudFront checks it against
    /// the URL as it was signed. A CloudFront Function or Lambda@Edge that
    /// reads the query on viewer request needs its keys added with
    /// [`Profile::keys`].
    pub fn cloudfront(
        cache_policy: CloudFrontQueryStrings,
        origin_request_policy: CloudFrontQueryStrings,
        signed_urls: bool,
    ) -> Self {
        const NAME: &str = "CloudFront distribution";
        let signature: &[&str] = if signed_urls {
            CLOUDFRONT_SIGNATURE_KEYS
        } else {
            &[]
        };
        let policies = [
            ("cache", cache_policy),
            ("origin request", origin_request_policy),
        ];
        let mut keys: Vec<String> = signature.iter().map(|key| key.to_string()).collect();
        for (policy, query_strings) in policies {
            match query_strings {
                CloudFrontQueryStrings::None => {}
                CloudFrontQueryStrings::Allowlist(allowed) => keys.extend(allowed),
                CloudFrontQueryStrings::All => {
                    return Self::everything(
                        NAME,
                        format!("its {policy} policy forwards every query string"),
                    );
                }
                CloudFrontQueryStrings::AllExcept(_) => {
                    return Self::everything(
                        NAME,
                        format!("its {policy} policy forwards every query string but some"),
                    );
                }
            }
        }
        Self::keys(NAME, keys).passthrough_if_present(signature.iter().copied())
    }

    /// Whether every key takes a single value, which lets the route sort its
    /// kept parameters. [`Profile::of`] works this out from the type, and
    /// `false` there turns sorting off for the route; the other profiles
    /// default to `false`.
    pub fn single_valued(mut self, single_valued: bool) -> Self {
        self.single_valued = single_valued;
        self
    }

    /// Matches keys without regard to ASCII case, for an origin that treats
    /// `versionId` and `VersionID` alike.
    pub fn ignore_case(mut self, ignore_case: bool) -> Self {
        self.ignore_case = ignore_case;
        self
    }

    /// Leaves the URL alone whenever any of `keys` may be present, as when a
    /// signature covers the whole query.
    ///
    /// The check ignores case, and a key holding `%` or `+` counts too,
    /// because it could decode to one of `keys`.
    pub fn passthrough_if_present(
        mut self,
        keys: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.passthrough.extend(keys.into_iter().map(Into::into));
        self
    }
}
