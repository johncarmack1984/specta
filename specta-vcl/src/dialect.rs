use std::fmt;

/// The VCL dialect to generate.
///
/// Both dialects get the same guard, route matching and filter patterns:
/// Vinyl, Varnish and Fastly all run PCRE2 on the URL's bytes, and they agree
/// on how `regsub` fills in `\1` to `\9`. The dialects differ in how the file
/// is wired in, and in sorting, which only [`Dialect::Vinyl`] offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Dialect {
    /// VCL 4.1 for Vinyl Cache and Varnish: a file to `include`, whose
    /// subroutine `vcl_recv` calls.
    #[default]
    Vinyl,
    /// Fastly VCL: subroutines for an init snippet or a custom VCL file, which
    /// `vcl_recv` or a recv snippet calls.
    Fastly,
}

impl fmt::Display for Dialect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Vinyl => "Vinyl and Varnish VCL",
            Self::Fastly => "Fastly VCL",
        })
    }
}
