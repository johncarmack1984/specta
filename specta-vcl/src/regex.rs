//! The PCRE2 patterns the generated VCL runs.
//!
//! Every pattern is written for Vinyl's `regsub`/`regsuball`, which call
//! PCRE2 on the URL's bytes. Literal text is escaped byte by byte, so a
//! pattern holds only ASCII, never a `"` or `}`, and survives a VCL long
//! string (`{"..."}`) unchanged.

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

/// Matches `host`, case-insensitively, with or without a port.
///
/// Letters become two-letter classes rather than `(?i)`, so the pattern means
/// the same to every regex engine that reads it.
pub(crate) fn host(host: &str) -> String {
    let mut out = String::from("^");
    for byte in host.bytes() {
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
    out.push_str(r"(?::[0-9]+)?\z");
    out
}

/// One query segment worth keeping, as the body of a capture group: a key
/// in `names` with or without a value, or any segment whose key holds `%` or
/// `+`, which `form_urlencoded` decodes and so might spell a kept key.
///
/// `names` must be raw keys (see [`is_raw_key_byte`]), longest first. The
/// alternation stays flat, since PCRE2 counts nested groups against
/// `pcre2_depth_limit` when JIT is off; the lookahead, not the order, decides
/// that `cursor` does not match `cursorName=1`.
fn keep(names: &[String]) -> String {
    let encoded = r"[^=&%+]*+[%+][^&]*+";
    if names.is_empty() {
        return encoded.to_string();
    }
    let alternation = names
        .iter()
        .map(|name| escape(name))
        .collect::<Vec<_>>()
        .join("|");
    format!(r"(?:{alternation})(?:=[^&]*+)?(?=&|\z)|{encoded}")
}

/// The `regsuball` pattern that drops every query segment [`keep`] rejects.
///
/// Each match is one segment with its separator. The first `?` is always
/// kept (group 1), a kept first segment is group 2 and a kept later segment
/// with its `&` is group 3; Vinyl's `VRE_sub` writes a group that did not
/// take part as nothing, so the replacement `\1\2\3` deletes a dropped
/// segment whole.
pub(crate) fn filter(names: &[String]) -> String {
    let keep = keep(names);
    format!(r"(\?)({keep})?[^&]*+|(&(?:{keep}))|&[^&]*+")
}

/// The replacement for [`filter`].
pub(crate) const FILTER_REPLACEMENT: &str = r"\1\2\3";

/// Removes the `&` a dropped first segment leaves after the `?`.
pub(crate) const LEADING_AMPERSAND: &str = r"^([^?]*+\?)&+";

/// Removes a `?` with nothing after it.
pub(crate) const EMPTY_QUERY: &str = r"^([^?]*+)\?\z";

/// The replacement for [`LEADING_AMPERSAND`] and [`EMPTY_QUERY`].
pub(crate) const KEEP_FIRST_GROUP: &str = r"\1";
