// `specta_serde::deserialize_keys`: the top-level keys serde reads when it
// deserializes a struct, which a query-string or form consumer needs exactly.

use std::{collections::HashMap, fmt::Write as _};

use serde::{Deserialize, Deserializer};
use specta::{Type, Types};
use specta_serde::{DeserializeKeys, ValueKind, deserialize_keys};

fn keys_of<T: Type>() -> DeserializeKeys {
    let mut types = Types::default();
    let dt = T::definition(&mut types);
    deserialize_keys(&types, &dt).expect("the fixture's serde attributes are well formed")
}

fn render(keys: &DeserializeKeys) -> String {
    let mut out = String::new();
    for key in &keys.keys {
        let value = match key.value {
            ValueKind::Single => "single",
            ValueKind::Sequence => "sequence",
            ValueKind::Other => "other",
            _ => "unknown",
        };
        let _ = write!(out, "{} ({value}", key.name);
        if key.optional {
            out.push_str(", optional");
        }
        if key.ty.is_none() {
            out.push_str(", no type");
        }
        out.push(')');
        if !key.aliases.is_empty() {
            let _ = write!(out, " aliases {}", key.aliases.join(", "));
        }
        if !key.through.is_empty() {
            let _ = write!(out, " through {}", key.through.join("."));
        }
        out.push('\n');
    }
    for reason in &keys.open {
        let _ = writeln!(out, "open: {reason}");
    }
    if keys.deny_unknown_fields {
        out.push_str("deny_unknown_fields\n");
    }
    out
}

/// vegify's catalog page, as `GET /api/content/recipes` deserializes it.
#[derive(Type, Deserialize, Default)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Page {
    pub(crate) sort: Sort,
    pub(crate) cursor: Option<String>,
    pub(crate) cursor_name: Option<String>,
    pub(crate) limit: Option<u32>,
    pub(crate) initial: Option<String>,
}

#[derive(Type, Deserialize, Default)]
#[specta(collect = false)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Sort {
    #[default]
    Newest,
    Oldest,
    NameAsc,
    NameDesc,
}

/// A low-latency HLS playlist request's delivery directives.
#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct BlockingReload {
    #[serde(rename = "_HLS_msn")]
    pub(crate) msn: Option<u64>,
    #[serde(rename = "_HLS_part")]
    pub(crate) part: Option<u64>,
    #[serde(rename = "_HLS_skip")]
    pub(crate) skip: Option<Skip>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) enum Skip {
    #[serde(rename = "YES")]
    Yes,
    #[serde(rename = "v2")]
    V2,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Search {
    pub(crate) q: String,
    #[serde(alias = "p", alias = "pg")]
    pub(crate) page: Option<u32>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Outer {
    pub(crate) a: u32,
    #[serde(flatten)]
    pub(crate) inner: Inner,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct Inner {
    pub(crate) b_value: u32,
    #[serde(flatten)]
    pub(crate) deeper: Deeper,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Deeper {
    pub(crate) c: Option<u32>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct WithOptionalFlatten {
    pub(crate) a: u32,
    #[serde(flatten)]
    pub(crate) extra: Option<Extra>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Extra {
    pub(crate) x: u32,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct OpenMap {
    pub(crate) a: u32,
    #[serde(flatten)]
    pub(crate) rest: HashMap<String, String>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct FlattenedEnum {
    pub(crate) a: u32,
    #[serde(flatten)]
    pub(crate) by: Lookup,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) enum Lookup {
    ById(u64),
    ByName(String),
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Skips {
    pub(crate) a: u32,
    #[serde(skip)]
    pub(crate) b: u32,
    #[serde(skip_deserializing)]
    pub(crate) c: u32,
    #[specta(skip)]
    pub(crate) d: Option<bool>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Paged<T> {
    #[serde(flatten)]
    pub(crate) filter: T,
    pub(crate) page: Option<u32>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct TagFilter {
    pub(crate) tag: Vec<String>,
    pub(crate) kind: Option<Sort>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Node {
    pub(crate) a: u32,
    #[serde(flatten)]
    pub(crate) next: Option<Box<Node>>,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(deny_unknown_fields)]
pub(crate) struct Strict {
    pub(crate) a: u32,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct DenyInFlatten {
    pub(crate) a: u32,
    #[serde(flatten)]
    pub(crate) strict: Strict,
}

fn upper<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer).map(|value| value.map(|s| s.to_uppercase()))
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(transparent)]
pub(crate) struct Id(String);

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Values {
    pub(crate) id: Id,
    pub(crate) ids: Vec<Id>,
    pub(crate) lookup: Lookup,
    pub(crate) pair: (u32, u32),
    #[serde(deserialize_with = "upper")]
    pub(crate) shout: Option<String>,
    #[specta(type = String)]
    pub(crate) overridden: u64,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct PageWire {
    pub(crate) from_wire: String,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[serde(from = "PageWire")]
pub(crate) struct PageFrom {
    pub(crate) value: String,
}

impl From<PageWire> for PageFrom {
    fn from(wire: PageWire) -> Self {
        Self {
            value: wire.from_wire,
        }
    }
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
#[specta(type = String)]
pub(crate) struct OverriddenContainer {
    pub(crate) a: u32,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct OverriddenFlatten {
    pub(crate) a: u32,
    #[serde(flatten)]
    #[specta(type = HashMap<String, String>)]
    pub(crate) rest: Extra,
}

#[derive(Type, Deserialize)]
#[specta(collect = false)]
pub(crate) struct Tuple(u32, u32);

#[test]
fn deserialize_keys_for_each_shape() {
    let cases = [
        ("page", keys_of::<Page>()),
        ("blocking_reload", keys_of::<BlockingReload>()),
        ("alias", keys_of::<Search>()),
        ("nested_flatten", keys_of::<Outer>()),
        ("optional_flatten", keys_of::<WithOptionalFlatten>()),
        ("flattened_map", keys_of::<OpenMap>()),
        ("flattened_enum", keys_of::<FlattenedEnum>()),
        ("skips", keys_of::<Skips>()),
        ("generic_flatten", keys_of::<Paged<TagFilter>>()),
        ("cycle", keys_of::<Node>()),
        ("deny_unknown_fields", keys_of::<Strict>()),
        ("deny_unknown_fields_in_flatten", keys_of::<DenyInFlatten>()),
        ("values", keys_of::<Values>()),
        ("from_conversion", keys_of::<PageFrom>()),
        ("overridden_container", keys_of::<OverriddenContainer>()),
        ("overridden_flatten", keys_of::<OverriddenFlatten>()),
        ("tuple", keys_of::<Tuple>()),
    ];
    let mut out = String::new();
    for (name, keys) in &cases {
        let _ = writeln!(out, "## {name}\n{}", render(keys));
    }
    insta::assert_snapshot!("deserialize-keys-shapes", out);
}

macro_rules! rename_all_fixtures {
    ($($ident:ident => $rule:literal),* $(,)?) => {
        $(
            #[derive(Type, Deserialize)]
            #[specta(collect = false)]
            #[serde(rename_all = $rule)]
            struct $ident {
                user_id: u32,
                html2text: u32,
                x: u32,
                #[serde(rename = "Kept_As-Is")]
                renamed: u32,
                #[serde(alias = "old_name")]
                new_name: u32,
            }
        )*

        fn rename_all_cases() -> Vec<(&'static str, DeserializeKeys)> {
            vec![$(($rule, keys_of::<$ident>())),*]
        }
    };
}

rename_all_fixtures! {
    Lower => "lowercase",
    Upper => "UPPERCASE",
    Pascal => "PascalCase",
    Camel => "camelCase",
    Snake => "snake_case",
    ScreamingSnake => "SCREAMING_SNAKE_CASE",
    Kebab => "kebab-case",
    ScreamingKebab => "SCREAMING-KEBAB-CASE",
}

#[test]
fn deserialize_keys_under_every_rename_all_rule() {
    let mut out = String::new();
    for (rule, keys) in rename_all_cases() {
        let _ = writeln!(out, "## {rule}\n{}", render(&keys));
    }
    insta::assert_snapshot!("deserialize-keys-rename-all", out);
}
