//! Models of how Akamai and CloudFront build a cache key and what they
//! forward, from their documentation, for the generated configuration.
//!
//! Akamai applies the last rule whose path pattern matches, keys on the
//! parameters `cacheKeyQueryParams` names, and forwards the whole query less
//! `removeQueryParameter`'s; CloudFront applies the first cache behavior whose
//! pattern matches and keys on, and forwards, the query strings its allowlist
//! names, as sent and in order. Akamai's regular expressions run in
//! fancy-regex, byte for byte, as in the VCL interpreter.

use fancy_regex::Regex;
use serde_json::Value;

use crate::cases::Case;

/// Whether `path` matches a CloudFront or Akamai path pattern, where `*`
/// matches any run of bytes and `?` any one byte.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let (pattern, path) = (pattern.as_bytes(), path.as_bytes());
    // `ends[j]`: the pattern so far matches `path[..j]`.
    let mut ends = vec![false; path.len() + 1];
    if let Some(first) = ends.first_mut() {
        *first = true;
    }
    for &token in pattern {
        let mut next = vec![false; path.len() + 1];
        let mut reached = false;
        for j in 0..=path.len() {
            let here = ends.get(j).copied().unwrap_or(false);
            let matched = match token {
                b'*' => {
                    reached |= here;
                    reached
                }
                b'?' => j > 0 && ends.get(j - 1).copied().unwrap_or(false),
                byte => {
                    j > 0
                        && ends.get(j - 1).copied().unwrap_or(false)
                        && path.get(j - 1) == Some(&byte)
                }
            };
            if let Some(cell) = next.get_mut(j) {
                *cell = matched;
            }
        }
        ends = next;
    }
    ends.last().copied().unwrap_or(false)
}

/// Each byte as the `char` with the same value, so a pattern's `\xHH` and
/// negated classes match bytes, as PCRE does without UTF mode.
fn to_chars(text: &str) -> String {
    text.bytes().map(char::from).collect()
}

fn key(segment: &str) -> &str {
    segment.split('=').next().unwrap_or_default()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The segments of `query` a `cacheKeyQueryParams` behavior keys on.
fn akamai_key<'a>(options: &Value, query: &'a str) -> Vec<&'a str> {
    let parameters = strings(&options["parameters"]);
    let segments = query.split('&');
    match options["behavior"].as_str() {
        Some("INCLUDE") => segments
            .filter(|segment| parameters.iter().any(|name| name == key(segment)))
            .collect(),
        Some("IGNORE") => segments
            .filter(|segment| !parameters.iter().any(|name| name == key(segment)))
            .collect(),
        Some("IGNORE_ALL") => Vec::new(),
        _ => segments.collect(),
    }
}

/// The Akamai rule, parsed for the model.
pub struct AkamaiRule {
    removed: Vec<String>,
    routes: Vec<AkamaiRoute>,
}

struct AkamaiRoute {
    pattern: String,
    cache_key: Value,
    /// The nested rule's checks and its cache key.
    whole_query: Option<(Vec<Regex>, Value)>,
}

fn cache_key_options(rule: &Value) -> Value {
    rule["behaviors"]
        .as_array()
        .and_then(|behaviors| {
            behaviors
                .iter()
                .find(|behavior| behavior["name"] == "cacheKeyQueryParams")
        })
        .map(|behavior| behavior["options"].clone())
        .unwrap_or(Value::Null)
}

impl AkamaiRule {
    pub fn parse(json: &str) -> Self {
        let root: Value = serde_json::from_str(json).expect("the rule is JSON");
        let removed = root["behaviors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|behavior| behavior["name"] == "removeQueryParameter")
            .flat_map(|behavior| strings(&behavior["options"]["parameters"]))
            .collect();
        let routes = root["children"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|child| AkamaiRoute {
                pattern: child["criteria"][0]["options"]["values"][0]
                    .as_str()
                    .expect("a route rule matches a path")
                    .to_string(),
                cache_key: cache_key_options(child),
                whole_query: child["children"].as_array().and_then(|nested| {
                    nested.first().map(|nested| {
                        let checks = nested["criteria"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|criterion| {
                                let pattern = criterion["options"]["regex"]
                                    .as_str()
                                    .expect("a check holds a regex");
                                Regex::new(pattern).expect("the regex compiles")
                            })
                            .collect();
                        (checks, cache_key_options(nested))
                    })
                }),
            })
            .collect();
        Self { removed, routes }
    }

    /// The URL the origin receives for `url`, and one rebuilt from its cache
    /// key: two URLs with the same key rebuild the same URL.
    pub fn apply(&self, url: &str) -> (String, String) {
        let Some((path, query)) = url.split_once('?') else {
            return (url.to_string(), url.to_string());
        };
        let mut cache_key = Value::Null;
        for route in &self.routes {
            if !glob_matches(&route.pattern, path) {
                continue;
            }
            cache_key = route.cache_key.clone();
            if let Some((checks, whole)) = &route.whole_query {
                let text = to_chars(query);
                if checks
                    .iter()
                    .any(|check| check.is_match(&text).expect("the check runs"))
                {
                    cache_key = whole.clone();
                }
            }
        }
        let forwarded: Vec<&str> = query
            .split('&')
            .filter(|segment| !self.removed.iter().any(|name| name == key(segment)))
            .collect();
        (
            format!("{path}?{}", forwarded.join("&")),
            format!("{path}?{}", akamai_key(&cache_key, query).join("&")),
        )
    }
}

/// The CloudFront settings, parsed for the model.
pub struct CloudFrontBehaviors {
    behaviors: Vec<(String, Value)>,
}

impl CloudFrontBehaviors {
    pub fn parse(json: &str) -> Self {
        let root: Value = serde_json::from_str(json).expect("the settings are JSON");
        let behaviors = root["CacheBehaviors"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|behavior| {
                (
                    behavior["PathPattern"]
                        .as_str()
                        .expect("a behavior has a path pattern")
                        .to_string(),
                    behavior["QueryStringsConfig"].clone(),
                )
            })
            .collect();
        Self { behaviors }
    }

    /// The URL the origin receives for `url`, which is its cache key too.
    pub fn apply(&self, url: &str) -> String {
        let Some((path, query)) = url.split_once('?') else {
            return url.to_string();
        };
        let config = self
            .behaviors
            .iter()
            .find(|(pattern, _)| glob_matches(pattern, path))
            .map(|(_, config)| config.clone())
            .unwrap_or(Value::Null);
        let items = strings(&config["QueryStrings"]["Items"]);
        let named = |segment: &str| items.iter().any(|name| name == key(segment));
        let kept: Vec<&str> = match config["QueryStringBehavior"].as_str() {
            Some("whitelist") => query.split('&').filter(|s| named(s)).collect(),
            Some("allExcept") => query.split('&').filter(|s| !named(s)).collect(),
            Some("none") => Vec::new(),
            _ => query.split('&').collect(),
        };
        format!("{path}?{}", kept.join("&"))
    }
}

/// `url` without the segments whose key is in `keys`.
pub fn without(url: &str, keys: &[&str]) -> String {
    match url.split_once('?') {
        Some((path, query)) => {
            let kept: Vec<&str> = query
                .split('&')
                .filter(|segment| !keys.contains(&key(segment)))
                .collect();
            format!("{path}?{}", kept.join("&"))
        }
        None => url.to_string(),
    }
}

/// Whether a segment of `url` percent-encodes or `+`-encodes a key the case
/// reads, which a CloudFront allowlist, matching names as sent, can't keep.
pub fn encodes_a_read_key(case: &Case, url: &str) -> bool {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    query.split('&').any(|segment| {
        let raw = key(segment);
        raw.contains(['%', '+'])
            && serde_urlencoded::from_str::<Vec<(String, String)>>(segment)
                .ok()
                .and_then(|pairs| pairs.into_iter().next())
                .is_some_and(|(decoded, _)| {
                    case.names
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&decoded))
                })
            && !case.names.contains(&raw)
    })
}
