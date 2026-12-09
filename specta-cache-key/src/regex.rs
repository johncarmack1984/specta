//! The PCRE patterns the generated configuration runs.
//!
//! The VCL patterns are written for Vinyl's `regsub`/`regsuball`, which call
//! PCRE2 on the URL's bytes, and Fastly's, which do the same; the Akamai
//! patterns are for its `regularExpression` criterion, also PCRE. Literal
//! text is escaped byte by byte, so a pattern holds only ASCII, never a `"`
//! or `}`, and survives a VCL long string (`{"..."}`) unchanged.

use std::fmt::Write as _;

/// The bytes a query-string key may hold when a client sends it without
/// percent-encoding: the query bytes `http` 1.x accepts, minus the ones
/// `form_urlencoded` gives a meaning (`&`, `=`, `%`, `+`).
pub(crate) fn is_raw_key_byte(byte: u8) -> bool {
    is_query_byte(byte) && !matches!(byte, b'&' | b'=' | b'%' | b'+')
}

/// The bytes `http` 1.x accepts in a query string, outside `#`.
pub(crate) fn is_query_byte(byte: u8) -> bool {
    matches!(byte, 0x21 | 0x24..=0x3b | 0x3d | 0x3f..=0x7e)
}

/// Writes `text` for PCRE2: letters, digits and `_` as they are, every other
/// byte as `\xHH`.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "\\x{byte:02x}");
        }
    }
    out
}

/// Matches a URL the filter may rewrite: at most `max_len` bytes, no `#`, and
/// a query made only of bytes `http` 1.x accepts.
///
/// hyper cuts a URL at `#`, which Vinyl passes through, so rewriting past one
/// would change what the origin reads. A query byte `http` rejects means the
/// origin answers 400, and dropping the parameter that held it would turn
/// that into a 200.
pub(crate) fn guard(max_len: usize) -> String {
    format!(r"^(?=.{{0,{max_len}}}\z)/[^?#]*+\?[\x21\x24-\x3b\x3d\x3f-\x7e]*+\z")
}

/// Writes `text` like [`escape`], with each letter as a two-letter class, so
/// it matches without regard to ASCII case.
///
/// Classes rather than `(?i)` keep the pattern meaning the same to every
/// regex engine that reads it.
fn escape_ignoring_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 4);
    for byte in text.bytes() {
        if byte.is_ascii_alphabetic() {
            let _ = write!(
                out,
                "[{}{}]",
                char::from(byte.to_ascii_uppercase()),
                char::from(byte.to_ascii_lowercase())
            );
        } else {
            out.push_str(&escape(&char::from(byte).to_string()));
        }
    }
    out
}

/// Matches `host`, case-insensitively, with or without a port.
pub(crate) fn host(host: &str) -> String {
    format!(r"^{}(?::[0-9]+)?\z", escape_ignoring_case(host))
}

/// The alternation of `names`, escaped, matching case when `ignore_case` is
/// false.
fn alternation(names: &[String], ignore_case: bool) -> String {
    names
        .iter()
        .map(|name| {
            if ignore_case {
                escape_ignoring_case(name)
            } else {
                escape(name)
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// One query segment worth keeping, as the body of a capture group: a key
/// in `names` with or without a value, or any segment whose key holds `%` or
/// `+`, which `form_urlencoded` decodes and so might spell a kept key.
///
/// `names` must be raw keys (see [`is_raw_key_byte`]), longest first. The
/// alternation stays flat, since PCRE2 counts nested groups against
/// `pcre2_depth_limit` when JIT is off; the lookahead, not the order, decides
/// that `cursor` does not match `cursorName=1`.
fn keep(names: &[String], ignore_case: bool) -> String {
    let encoded = r"[^=&%+]*+[%+][^&]*+";
    if names.is_empty() {
        return encoded.to_string();
    }
    let alternation = alternation(names, ignore_case);
    format!(r"(?:{alternation})(?:=[^&]*+)?(?=&|\z)|{encoded}")
}

/// The `regsuball` pattern that drops every query segment [`keep`] rejects.
///
/// Each match is one segment with its separator. The first `?` is always
/// kept (group 1), a kept first segment is group 2 and a kept later segment
/// with its `&` is group 3. Vinyl's `VRE_sub`, Varnish's, and falco's model of
/// Fastly all write a group that did not take part as nothing, so the
/// replacement `\1\2\3` deletes a dropped segment whole.
pub(crate) fn filter(names: &[String], ignore_case: bool) -> String {
    let keep = keep(names, ignore_case);
    format!(r"(\?)({keep})?[^&]*+|(&(?:{keep}))|&[^&]*+")
}

/// Matches a URL whose query may carry one of `keys`: the key itself, in any
/// case, or any key holding `%` or `+`, which could decode to one.
pub(crate) fn passthrough(keys: &[String]) -> String {
    format!(
        r"[?&](?:{})(?:[=&]|\z)|[?&][^=&%+]*+[%+]",
        alternation(keys, true)
    )
}

/// The `regsuball` pattern that drops every query segment whose key is one
/// of `keys`, as sent, with its separator, and keeps every other byte.
///
/// Like [`filter`], each match is whole segments, so a `?` or a key inside
/// another segment's value never starts a match. The first match is the `?`
/// (group 1), any edge segments right after it with their `&`, and then the
/// first other segment (group 2), so no `&` is left after the `?`. A later
/// edge segment goes with its `&`, and a later other segment with its `&` is
/// group 3, so the replacement is [`FILTER_REPLACEMENT`] too.
pub(crate) fn remove(keys: &[String]) -> String {
    let segment = format!(r"(?:{})(?:=[^&]*+)?(?=&|\z)", alternation(keys, false));
    format!(r"(\?)(?:{segment}&)*+(?:{segment}\z|([^&]*+))|&{segment}|(&[^&]*+)")
}

/// A URL whose query has two or more parameters, so sorting can change it.
pub(crate) const SORTABLE: &str = r"\?[^&]*+&";

/// A URL whose query holds `%` or `+`. Fastly doesn't document how
/// `querystring.sort` treats percent-encoding, and falco's model of it
/// decodes keys without encoding them again, which would turn `%26` into a
/// separator, so the Fastly VCL sorts only queries without either byte.
pub(crate) const UNSORTABLE_ON_FASTLY: &str = r"\?[^%+]*+[%+]";

/// Where a query segment starts in Akamai's `AK_QUERY`, whether or not the
/// variable holds the leading `?`.
const AKAMAI_SEGMENT: &str = r"(?:^|[?&])";

/// Matches a query that carries one of `keys`, in any case, other than one
/// of `except` exactly as written.
pub(crate) fn akamai_any_of(keys: &[String], except: &[String]) -> String {
    let except = if except.is_empty() {
        String::new()
    } else {
        format!(r"(?!(?:{})(?:[=&]|\z))", alternation(except, false))
    };
    format!(
        r"{AKAMAI_SEGMENT}{except}(?:{})(?:[=&]|\z)",
        alternation(keys, true)
    )
}

/// Matches a query holding a byte `http` 1.x rejects, so the origin answers
/// 400 whatever else the query says.
pub(crate) const AKAMAI_REJECTED_BYTE: &str = r"[^\x21\x24-\x3b\x3d\x3f-\x7e]";

/// Matches a query with a key holding `%` or `+`, which the origin decodes
/// and so might read as one of its keys.
pub(crate) const AKAMAI_ENCODED_KEY: &str = r"(?:^|[?&])[^=&%+]*+[%+]";

/// Matches a query with a key equal to one of `names` without regard to
/// case but not byte for byte, such as `VERSIONID` for `versionId`.
pub(crate) fn akamai_case_variant(names: &[String]) -> String {
    format!(
        r"{AKAMAI_SEGMENT}(?!(?:{})(?:[=&]|\z))(?:{})(?:[=&]|\z)",
        alternation(names, false),
        alternation(names, true)
    )
}

/// Matches a query in which one of `names` appears twice.
pub(crate) fn akamai_repeated(names: &[String]) -> String {
    format!(
        r"{AKAMAI_SEGMENT}({})(?:=[^&]*+)?&(?:[^&]*+&)*?\1(?:[=&]|\z)",
        alternation(names, false)
    )
}

/// The replacement for [`filter`].
pub(crate) const FILTER_REPLACEMENT: &str = r"\1\2\3";

/// Removes the `&` a dropped first segment leaves after the `?`.
pub(crate) const LEADING_AMPERSAND: &str = r"^([^?]*+\?)&+";

/// Removes a `?` with nothing after it.
pub(crate) const EMPTY_QUERY: &str = r"^([^?]*+)\?\z";

/// The replacement for [`LEADING_AMPERSAND`] and [`EMPTY_QUERY`].
pub(crate) const KEEP_FIRST_GROUP: &str = r"\1";
