//! Runs the VCL specta-cache-key generates the way Vinyl or Fastly would.
//!
//! The interpreter reads the generated text back (the guard, the edge-key
//! statements, the route branches and each route's statements) and executes
//! it with fancy-regex.
//! Each URL byte becomes the `char` with the same value, so a pattern's
//! `\xHH`, `.` and negated classes match bytes, as they do in PCRE2 without
//! UTF mode. `regsub` and `regsuball` copy `VRE_sub` in Vinyl's
//! `lib/libvinyl/vre.c`: groups up to `\9`, an unset group written as
//! nothing, and each later match starting where the last one ended.
//! `std.querysort` copies `vmod/vmod_std_querysort.c`, with a stable sort
//! where Vinyl's `qsort` may order equal parameters either way.
//! `querystring.sort` follows Fastly's documentation: parameters with no key
//! dropped, the rest sorted by key, byte by byte and stable, and a URL with
//! 32 or more parameters left as it is.

use std::cmp::Ordering;

use fancy_regex::Regex;

/// A generated VCL file, parsed.
pub struct Program {
    guard: Regex,
    host: Option<Regex>,
    /// Statements every admitted URL goes through before routing, such as
    /// dropping the keys the edge consumes.
    steps: Vec<Step>,
    routes: Vec<RouteProgram>,
}

struct RouteProgram {
    matcher: Regex,
    /// Matches a URL the route leaves alone, such as one carrying a signature.
    passthrough: Option<Regex>,
    steps: Vec<Step>,
}

enum Step {
    Regsub {
        pattern: Regex,
        replacement: String,
    },
    Regsuball {
        pattern: Regex,
        replacement: String,
    },
    Querysort,
    /// `querystring.sort`, run when `when` matches and `unless` does not.
    FastlySort {
        when: Regex,
        unless: Regex,
    },
}

impl Program {
    /// Parses VCL generated with the subroutine prefix `prefix`.
    pub fn parse(vcl: &str, prefix: &str) -> Result<Self, String> {
        let recv = block(vcl, &format!("sub {prefix}_filter {{"))?;
        let guard = recv
            .iter()
            .find_map(|line| line.trim().strip_prefix("&& req.url ~ "))
            .ok_or("no guard in the filter subroutine")?;
        let pre_steps = steps(&recv)?;
        let host = recv
            .iter()
            .find_map(|line| line.trim().strip_prefix("&& req.http.host ~ "));

        let mut routes = Vec::new();
        for (index, line) in recv.iter().enumerate() {
            let trimmed = line.trim();
            let Some(condition) = trimmed
                .strip_prefix("if (req.url ~ ")
                .or_else(|| trimmed.strip_prefix("} elsif (req.url ~ "))
            else {
                continue;
            };
            let call = recv
                .get(index + 1)
                .and_then(|line| line.trim().strip_prefix("call "))
                .and_then(|call| call.strip_suffix(';'))
                .ok_or("a route branch does not call a subroutine")?;
            let body = block(vcl, &format!("sub {call} {{"))?;
            let passthrough = body
                .iter()
                .find_map(|line| line.trim().strip_prefix("if (req.url !~ "))
                .map(|condition| long_string(condition).and_then(regex))
                .transpose()?;
            routes.push(RouteProgram {
                matcher: regex(long_string(condition)?)?,
                passthrough,
                steps: steps(&body)?,
            });
        }

        Ok(Self {
            guard: regex(long_string(guard)?)?,
            host: host
                .map(|host| long_string(host).and_then(regex))
                .transpose()?,
            steps: pre_steps,
            routes,
        })
    }

    /// The URL Vinyl or Fastly would hand on after `call {prefix}_filter;`.
    pub fn run(&self, method: &str, host: &str, url: &[u8]) -> Result<Vec<u8>, String> {
        let mut text = to_chars(url);
        let host_matches = match &self.host {
            Some(pattern) => matches(pattern, &to_chars(host.as_bytes()))?,
            None => true,
        };
        if (method == "GET" || method == "HEAD") && host_matches && matches(&self.guard, &text)? {
            text = run_steps(&self.steps, text)?;
            for route in &self.routes {
                if matches(&route.matcher, &text)? {
                    if let Some(passthrough) = &route.passthrough
                        && matches(passthrough, &text)?
                    {
                        break;
                    }
                    text = run_steps(&route.steps, text)?;
                    break;
                }
            }
        }
        Ok(text
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect())
    }
}

fn run_steps(steps: &[Step], mut text: String) -> Result<String, String> {
    for step in steps {
        text = match step {
            Step::Regsub {
                pattern,
                replacement,
            } => substitute(pattern, &text, replacement, false)?,
            Step::Regsuball {
                pattern,
                replacement,
            } => substitute(pattern, &text, replacement, true)?,
            Step::Querysort => querysort(&text),
            Step::FastlySort { when, unless } => {
                if matches(when, &text)? && !matches(unless, &text)? {
                    fastly_sort(&text)
                } else {
                    text
                }
            }
        };
    }
    Ok(text)
}

/// The statements in `lines` that set `req.url`, with the condition
/// `querystring.sort` runs under.
fn steps(lines: &[&str]) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    let mut condition: Option<(Regex, Regex)> = None;
    for line in lines {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("if (req.url ~ ")
            && let Some((when, unless)) = rest.split_once(" && req.url !~ ")
        {
            condition = Some((regex(long_string(when)?)?, regex(long_string(unless)?)?));
        } else if line == "set req.url = querystring.sort(req.url);" {
            let (when, unless) = condition
                .take()
                .ok_or("querystring.sort outside its condition")?;
            steps.push(Step::FastlySort { when, unless });
        } else if line.starts_with("set req.url = ") {
            steps.push(step(line)?);
        }
    }
    Ok(steps)
}

/// The lines between `header` and the `}` that closes it.
fn block<'a>(vcl: &'a str, header: &str) -> Result<Vec<&'a str>, String> {
    let mut lines = vcl.lines().skip_while(|line| *line != header);
    if lines.next().is_none() {
        return Err(format!("no `{header}`"));
    }
    Ok(lines.take_while(|line| *line != "}").collect())
}

/// The text of the `{"..."}` long string that starts `text`.
fn long_string(text: &str) -> Result<&str, String> {
    let rest = text
        .strip_prefix("{\"")
        .ok_or_else(|| format!("no long string at `{text}`"))?;
    rest.find("\"}")
        .and_then(|end| rest.get(..end))
        .ok_or_else(|| format!("unterminated long string at `{text}`"))
}

fn step(line: &str) -> Result<Step, String> {
    if line == "set req.url = std.querysort(req.url);" {
        return Ok(Step::Querysort);
    }
    let (all, rest) = if let Some(rest) = line.strip_prefix("set req.url = regsuball(req.url, ") {
        (true, rest)
    } else if let Some(rest) = line.strip_prefix("set req.url = regsub(req.url, ") {
        (false, rest)
    } else {
        return Err(format!("unknown statement `{line}`"));
    };
    let pattern = long_string(rest)?;
    let replacement = rest
        .get(pattern.len() + 4..)
        .and_then(|tail| tail.strip_prefix(", \""))
        .and_then(|tail| tail.strip_suffix("\");"))
        .ok_or_else(|| format!("no replacement in `{line}`"))?
        .to_string();
    let pattern = regex(pattern)?;
    Ok(if all {
        Step::Regsuball {
            pattern,
            replacement,
        }
    } else {
        Step::Regsub {
            pattern,
            replacement,
        }
    })
}

fn regex(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|error| format!("`{pattern}`: {error}"))
}

fn to_chars(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

fn matches(pattern: &Regex, text: &str) -> Result<bool, String> {
    pattern
        .is_match(text)
        .map_err(|error| format!("matching `{text}`: {error}"))
}

/// `VRE_sub`: replaces the first match, or every match when `all` is set.
fn substitute(pattern: &Regex, text: &str, replacement: &str, all: bool) -> Result<String, String> {
    let mut out = String::new();
    let mut offset = 0;
    while let Some(captures) = pattern
        .captures_from_pos(text, offset)
        .map_err(|error| format!("matching `{text}`: {error}"))?
    {
        let whole = captures.get(0).ok_or("a match without group 0")?;
        if whole.start() == whole.end() {
            // Vinyl would accept an empty first match and skip later ones
            // (PCRE2_NOTEMPTY); a generated pattern should match neither.
            return Err(format!("empty match in `{text}` at {}", whole.start()));
        }
        out.push_str(
            text.get(offset..whole.start())
                .ok_or("a match before the offset")?,
        );
        expand(replacement, &captures, pattern.captures_len(), &mut out);
        offset = whole.end();
        if !all {
            break;
        }
    }
    out.push_str(text.get(offset..).ok_or("an offset past the end")?);
    Ok(out)
}

/// Writes `replacement` with `\0` to `\9` filled in, as `VRE_sub` does: a
/// group the pattern has but the match did not set is written as nothing, and
/// a backslash before anything but a digit is dropped.
fn expand(
    replacement: &str,
    captures: &fancy_regex::Captures<'_>,
    groups: usize,
    out: &mut String,
) {
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' || chars.peek().is_none() {
            out.push(c);
            continue;
        }
        let Some(next) = chars.next() else {
            break;
        };
        match next.to_digit(10) {
            Some(group) => {
                let group = group as usize;
                if group < groups.min(10)
                    && let Some(matched) = captures.get(group)
                {
                    out.push_str(matched.as_str());
                }
            }
            None => out.push(next),
        }
    }
}

/// `std.querysort`: a URL without a `?`, or without a `&` after it, comes
/// back as it was; otherwise the non-empty parameters are sorted by
/// `vmod_std_querysort.c`'s comparator and joined with `&`.
fn querysort(text: &str) -> String {
    let Some((path, query)) = text.split_once('?') else {
        return text.to_string();
    };
    if !query.contains('&') {
        return text.to_string();
    }
    let mut params: Vec<&str> = query.split('&').filter(|param| !param.is_empty()).collect();
    params.sort_by(|a, b| compare_params(a, b));
    format!("{path}?{}", params.join("&"))
}

/// The comparator: bytes up to the shorter parameter, so one that is a prefix
/// of the other compares equal.
fn compare_params(a: &str, b: &str) -> Ordering {
    a.bytes()
        .zip(b.bytes())
        .find(|(x, y)| x != y)
        .map_or(Ordering::Equal, |(x, y)| x.cmp(&y))
}

/// `querystring.sort` as Fastly documents it: parameters with no key are
/// dropped, a URL with 32 or more parameters is left as it is, and the rest
/// are sorted by key, byte by byte, keeping repeated keys in order.
fn fastly_sort(text: &str) -> String {
    let Some((path, query)) = text.split_once('?') else {
        return text.to_string();
    };
    let mut params: Vec<&str> = query
        .split('&')
        .filter(|param| !param.split('=').next().unwrap_or_default().is_empty())
        .collect();
    if params.len() >= 32 {
        return text.to_string();
    }
    params.sort_by(|a, b| {
        let key = |param: &str| param.split('=').next().unwrap_or_default().to_string();
        key(a).cmp(&key(b))
    });
    format!("{path}?{}", params.join("&"))
}
