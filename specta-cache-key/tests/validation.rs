//! Checks the Akamai rule and the CloudFront settings against their
//! platforms' own validation.
//!
//! With the AWS CLI on `PATH`, a test runs the CLI's parameter validation on
//! each cache policy and on a distribution holding each path pattern, against
//! an endpoint that isn't there, so nothing leaves the machine. With
//! `SPECTA_AKAMAI_RULE_FORMAT` naming a rule format file from Akamai's
//! Terraform provider (`pkg/providers/property/ruleformats/rule_format_*.gen.go`,
//! generated from the Property Manager API's rule format schemas), a test
//! checks every behavior and criterion the rule uses against it. Without them
//! the tests report that they skipped. PAPI's own validation, a dry run that
//! saves nothing, needs Akamai API credentials and a property version, so the
//! provider's schema stands in for it.

use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};

use fancy_regex::Regex;
use serde_json::Value;
use specta_cache_key::{Akamai, CloudFront, CloudFrontQueryStrings, Profile, Route, Routes};

/// The keys the edge reads and removes.
const EDGE_KEYS: &[&str] = &["token"];

/// A route table that reaches every shape the renderers write: include
/// lists on patterns that overlap, an origin that reads nothing, one that
/// matches case and checks signatures, and one that may read anything.
fn routes() -> Routes {
    Routes::new()
        .route(Route::get("/api/items").profile(Profile::keys(
            "items service",
            ["cursor", "pageSize", "tag"],
        )))
        .route(Route::get("/api/items/{id}/tags").profile(Profile::keys("tags service", ["tag"])))
        .route(Route::get("/api/items/{id}").profile(Profile::keys("item service", ["fields"])))
        .route(Route::get("/assets/{key}").profile(Profile::cloudfront(
            CloudFrontQueryStrings::None,
            CloudFrontQueryStrings::None,
            false,
        )))
        .route(Route::get("/media/{key}").profile(Profile::s3()))
        .route(Route::get("/feed").profile(Profile::everything(
            "feed service",
            "it forwards the query to partners",
        )))
}

/// Runs the AWS CLI's parameter validation on `args`, against an endpoint
/// nothing listens on, and returns its error output. A config the CLI
/// accepts fails only for the missing endpoint.
fn aws_validates(dir: &std::path::Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new("aws")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("AWS_CONFIG_FILE", dir.join("none"))
        .env("AWS_SHARED_CREDENTIALS_FILE", dir.join("none"))
        .env("AWS_REGION", "us-east-1")
        .env("AWS_MAX_ATTEMPTS", "1")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .env("AWS_PAGER", "")
        .args(args)
        .args([
            "--endpoint-url",
            "http://127.0.0.1:9",
            "--no-sign-request",
            "--cli-connect-timeout",
            "2",
        ])
        .output()
        .map_err(|error| error.to_string())?;
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if stderr.contains("Could not connect to the endpoint URL") {
        Ok(())
    } else {
        Err(stderr)
    }
}

#[test]
fn the_aws_cli_accepts_every_cache_policy_and_path_pattern() {
    if Command::new("aws").arg("--version").output().is_err() {
        eprintln!("skipped: the AWS CLI is not on PATH");
        return;
    }
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("specta-cache-key-cloudfront");
    fs::create_dir_all(&dir).expect("the scratch directory exists");
    for signed_urls in [false, true] {
        let json = CloudFront::default()
            .signed_urls(signed_urls)
            .edge_keys(EDGE_KEYS.iter().copied())
            .export(&routes())
            .expect("the route table is valid");
        let root: Value = serde_json::from_str(&json).expect("the settings are JSON");
        let behaviors = root["CacheBehaviors"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(!behaviors.is_empty(), "no cache behaviors");
        for (index, behavior) in behaviors.iter().enumerate() {
            let policy = serde_json::json!({
                "Name": format!("specta-{index}"),
                "MinTTL": 1,
                "ParametersInCacheKeyAndForwardedToOrigin": {
                    "EnableAcceptEncodingGzip": true,
                    "HeadersConfig": { "HeaderBehavior": "none" },
                    "CookiesConfig": { "CookieBehavior": "none" },
                    "QueryStringsConfig": behavior["QueryStringsConfig"],
                },
            });
            let path = dir.join(format!("policy-{signed_urls}-{index}.json"));
            fs::write(&path, policy.to_string()).expect("the policy is written");
            let argument = format!("file://{}", path.display());
            let checked = aws_validates(
                &dir,
                &[
                    "cloudfront",
                    "create-cache-policy",
                    "--cache-policy-config",
                    &argument,
                ],
            );
            assert!(checked.is_ok(), "{}: {checked:?}", behavior["PathPattern"]);
        }
        let items: Vec<Value> = behaviors
            .iter()
            .map(|behavior| {
                serde_json::json!({
                    "PathPattern": behavior["PathPattern"],
                    "TargetOriginId": "origin",
                    "ViewerProtocolPolicy": "allow-all",
                    "CachePolicyId": "00000000-0000-0000-0000-000000000000",
                })
            })
            .collect();
        let distribution = serde_json::json!({
            "CallerReference": "specta-cache-key",
            "Comment": "specta-cache-key path patterns",
            "Enabled": false,
            "Origins": { "Quantity": 1, "Items": [{
                "Id": "origin",
                "DomainName": "origin.example.com",
                "CustomOriginConfig": {
                    "HTTPPort": 80,
                    "HTTPSPort": 443,
                    "OriginProtocolPolicy": "https-only",
                },
            }]},
            "DefaultCacheBehavior": {
                "TargetOriginId": "origin",
                "ViewerProtocolPolicy": "allow-all",
                "CachePolicyId": "00000000-0000-0000-0000-000000000000",
            },
            "CacheBehaviors": { "Quantity": items.len(), "Items": items },
        });
        let path = dir.join(format!("distribution-{signed_urls}.json"));
        fs::write(&path, distribution.to_string()).expect("the distribution is written");
        let argument = format!("file://{}", path.display());
        let checked = aws_validates(
            &dir,
            &[
                "cloudfront",
                "create-distribution",
                "--distribution-config",
                &argument,
            ],
        );
        assert!(checked.is_ok(), "the distribution: {checked:?}");
    }
}

/// One option in a rule format schema: its Terraform type and, for an enum,
/// the values it allows.
#[derive(Debug)]
struct OptionSchema {
    kind: String,
    allowed: Option<Vec<String>>,
}

/// The block that follows `marker` in Go source, from its `{` to the brace
/// that closes it, skipping braces inside string literals.
fn go_block<'a>(source: &'a str, marker: &str) -> Option<&'a str> {
    let start = source.find(marker)? + marker.len();
    let rest = source.get(start..)?;
    let open = rest.find('{')?;
    let mut depth = 0_usize;
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    for (offset, c) in rest.get(open..)?.char_indices() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' && quote == '"' {
                escaped = true;
            } else if c == quote {
                in_string = None;
            }
            continue;
        }
        match c {
            '"' | '`' => in_string = Some(c),
            '{' => depth += 1,
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return rest.get(open..=open + offset);
                }
            }
            _ => {}
        }
    }
    None
}

/// The options of `item` (`cache_key_query_params`, `path`, ...) in the
/// `section` function of a provider rule format file.
fn item_options(source: &str, section: &str, item: &str) -> Option<BTreeMap<String, OptionSchema>> {
    let section = go_block(source, section)?;
    let block = go_block(section, &format!("\"{item}\": "))?;
    let schema = go_block(block, "Schema: map[string]*schema.Schema")?;
    let option = Regex::new(r#"(?m)^\s*"([a-z0-9_]+)": \{"#).ok()?;
    let mut options = BTreeMap::new();
    for found in option.captures_iter(schema) {
        let found = found.ok()?;
        let name = found.get(1)?.as_str();
        let body = go_block(schema, &format!("\"{name}\": "))?;
        let kind = Regex::new(r"Type:\s+schema\.Type(\w+)")
            .ok()?
            .captures(body)
            .ok()??
            .get(1)?
            .as_str()
            .to_string();
        let allowed = Regex::new(r#"StringInSlice\(\[\]string\{([^}]*)\}"#)
            .ok()?
            .captures(body)
            .ok()?
            .and_then(|list| list.get(1))
            .map(|list| {
                list.as_str()
                    .split(',')
                    .map(|value| value.trim().trim_matches('"').to_string())
                    .filter(|value| !value.is_empty())
                    .collect()
            });
        options.insert(name.to_string(), OptionSchema { kind, allowed });
    }
    Some(options)
}

fn snake_case(camel: &str) -> String {
    let mut out = String::new();
    for c in camel.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Checks one behavior or criterion against the schema's options for it.
fn check_options(item: &Value, schema: &BTreeMap<String, OptionSchema>) -> Result<(), String> {
    let name = item["name"].as_str().unwrap_or_default();
    let options = item["options"]
        .as_object()
        .ok_or_else(|| format!("{name} has no options"))?;
    for (option, value) in options {
        let entry = schema
            .get(&snake_case(option))
            .ok_or_else(|| format!("{name} has no option {option}"))?;
        let fits = match entry.kind.as_str() {
            "String" => value.is_string(),
            "Bool" => value.is_boolean(),
            "List" => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            "Int" | "Float" => value.is_number(),
            _ => false,
        };
        if !fits {
            return Err(format!("{name}.{option} is not a {}", entry.kind));
        }
        if let (Some(allowed), Some(value)) = (&entry.allowed, value.as_str())
            && !allowed.iter().any(|candidate| candidate == value)
        {
            return Err(format!(
                "{name}.{option} is {value}, not one of {allowed:?}"
            ));
        }
    }
    Ok(())
}

fn walk<'a>(rule: &'a Value, out: &mut Vec<(&'static str, &'a Value)>) {
    for behavior in rule["behaviors"].as_array().into_iter().flatten() {
        out.push(("behavior", behavior));
    }
    for criterion in rule["criteria"].as_array().into_iter().flatten() {
        out.push(("criterion", criterion));
    }
    for child in rule["children"].as_array().into_iter().flatten() {
        walk(child, out);
    }
}

#[test]
fn the_akamai_rule_fits_the_rule_format_schema() {
    let Some(path) = std::env::var_os("SPECTA_AKAMAI_RULE_FORMAT").map(PathBuf::from) else {
        eprintln!(
            "skipped: set SPECTA_AKAMAI_RULE_FORMAT to a rule_format_*.gen.go file from Akamai's Terraform provider to run this test"
        );
        return;
    };
    let source = fs::read_to_string(&path).expect("the rule format file reads");
    let version = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.strip_prefix("rule_format_"))
        .and_then(|stem| stem.strip_suffix(".gen"))
        .expect("a rule_format_vYYYY_MM_DD.gen.go file")
        .replace('_', "")
        .to_uppercase();
    let behaviors = format!("func getBehaviorsSchema{version}()");
    let criteria = format!("func getCriteriaSchema{version}()");

    for json in [
        Akamai::default()
            .edge_keys(EDGE_KEYS.iter().copied())
            .export(&routes())
            .expect("the route table is valid"),
        Akamai::default()
            .export(&routes())
            .expect("the route table is valid"),
    ] {
        let root: Value = serde_json::from_str(&json).expect("the rule is JSON");
        let mut items = Vec::new();
        walk(&root, &mut items);
        assert!(!items.is_empty(), "the rule uses no behaviors or criteria");
        for (kind, item) in items {
            let name = item["name"]
                .as_str()
                .expect("a named behavior or criterion");
            let section = if kind == "behavior" {
                &behaviors
            } else {
                &criteria
            };
            let schema = item_options(&source, section, &snake_case(name)).unwrap_or_default();
            assert!(
                !schema.is_empty(),
                "{} has no {kind} {name}",
                path.display()
            );
            let checked = check_options(item, &schema);
            assert!(checked.is_ok(), "{checked:?}");
        }
    }
}
