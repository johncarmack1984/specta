//! Decides, route by route, which query keys the generated configuration
//! keeps.

use std::{collections::BTreeSet, iter};

use specta::Types;
use specta_serde::{DeserializeKeys, ValueKind, deserialize_keys};

use crate::{
    Error,
    probe::Probed,
    profile::Reads,
    route::{QueryType, Route, Routes},
    template::Template,
};

/// The most keys one route may keep: room for the S3 profile's 91 and a
/// shield's. The tests run a route that size through vinyld and falco, so a
/// longer pattern would need testing of its own.
const MAX_KEYS: usize = 128;

/// What the generated configuration does with one route.
#[derive(Debug, Clone)]
pub(crate) struct RoutePlan<'a> {
    pub(crate) path: &'a str,
    pub(crate) template: Template,
    pub(crate) status: Status,
}

#[derive(Debug, Clone)]
pub(crate) enum Status {
    /// Keep these keys and drop the rest.
    Filter(Filter),
    /// Leave the query as sent, for this reason.
    Untouched(String),
}

#[derive(Debug, Clone)]
pub(crate) struct Filter {
    /// The profiles the keys come from, by name.
    pub(crate) sources: Vec<String>,
    /// Every key and alias the profiles read.
    pub(crate) names: BTreeSet<String>,
    /// Whether every key takes a single value.
    pub(crate) single_valued: bool,
    /// Whether keys match without regard to ASCII case.
    pub(crate) ignore_case: bool,
    /// Keys whose presence leaves the URL alone.
    pub(crate) passthrough: BTreeSet<String>,
    /// Keys an origin reads that the edge consumes first, as sent. Another
    /// spelling, such as another case, still reaches the origin.
    pub(crate) consumed: BTreeSet<String>,
}

impl Filter {
    fn absorb(&mut self, other: &Self) {
        for source in &other.sources {
            if !self.sources.contains(source) {
                self.sources.push(source.clone());
            }
        }
        self.names.extend(other.names.iter().cloned());
        self.single_valued &= other.single_valued;
        // Keeping more keys, or leaving more URLs alone, only costs hit rate.
        self.ignore_case |= other.ignore_case;
        self.passthrough.extend(other.passthrough.iter().cloned());
    }
}

/// Plans every route from its own profiles, in declaration order.
///
/// [`resolve`] then accounts for routes that can share a URL, which depends
/// on how the target matches paths.
pub(crate) fn plan(routes: &Routes) -> Result<Vec<RoutePlan<'_>>, Error> {
    let mut plans: Vec<RoutePlan<'_>> = Vec::with_capacity(routes.routes.len());
    for route in &routes.routes {
        let template = Template::parse(&route.path).map_err(|reason| Error::InvalidPath {
            path: route.path.to_string(),
            reason,
        })?;
        if let Some(previous) = plans.iter().find(|plan| plan.template == template) {
            return Err(Error::DuplicateRoute {
                first: previous.path.to_string(),
                second: route.path.to_string(),
            });
        }
        let status = if route.untouched {
            Status::Untouched("declared untouched".to_string())
        } else {
            own_status(route)?
        };
        plans.push(RoutePlan {
            path: &route.path,
            template,
            status,
        });
    }
    Ok(plans)
}

/// Gives each filtered route the keys of every route whose URLs its matcher
/// can also match, notes the ones the edge consumes, and sorts the routes into
/// the order the target tests them.
///
/// `matches(a, b)` says whether a URL the target sends to route `a` can be
/// one route `b` serves. A route that may get another route's URL keeps that
/// route's keys too, and stays untouched when that route is untouched.
pub(crate) fn resolve<'a>(
    plans: Vec<RoutePlan<'a>>,
    matches: impl Fn(&Template, &Template) -> bool,
    edge_keys: &BTreeSet<String>,
) -> Vec<RoutePlan<'a>> {
    let statuses: Vec<Status> = plans
        .iter()
        .enumerate()
        .map(|(index, plan)| {
            let Status::Filter(mine) = &plan.status else {
                return plan.status.clone();
            };
            let mut filter = mine.clone();
            for (other_index, other) in plans.iter().enumerate() {
                if other_index == index || !matches(&plan.template, &other.template) {
                    continue;
                }
                match &other.status {
                    Status::Untouched(_) => {
                        return Status::Untouched(format!(
                            "it can get URLs for `{}`, which is left untouched",
                            other.path
                        ));
                    }
                    Status::Filter(theirs) => filter.absorb(theirs),
                }
            }
            // The edge consumes these spellings before an origin could read
            // them. The names stay, since another spelling of one still
            // reaches an origin that ignores case; each target leaves out
            // only the exact spelling.
            filter.consumed = filter.names.intersection(edge_keys).cloned().collect();
            Status::Filter(filter)
        })
        .collect();
    let mut plans: Vec<RoutePlan<'a>> = plans
        .into_iter()
        .zip(statuses)
        .map(|(plan, status)| RoutePlan { status, ..plan })
        .collect();
    plans.sort_by(|a, b| (a.template.precedence(), a.path).cmp(&(b.template.precedence(), b.path)));
    plans
}

/// The route's status from its own profiles, before overlaps.
fn own_status(route: &Route) -> Result<Status, Error> {
    if route.profiles.is_empty() {
        return Err(Error::MissingQuery {
            path: route.path.to_string(),
        });
    }

    let mut types = Types::default();
    let mut filter = Filter {
        sources: Vec::new(),
        names: BTreeSet::new(),
        single_valued: true,
        ignore_case: false,
        passthrough: BTreeSet::new(),
        consumed: BTreeSet::new(),
    };
    for profile in &route.profiles {
        match &profile.reads {
            Reads::Everything(reason) => {
                return Ok(Status::Untouched(format!(
                    "{} may read any key: {reason}",
                    profile.name
                )));
            }
            Reads::Keys(keys) => {
                filter.names.extend(keys.iter().cloned());
                filter.single_valued &= profile.single_valued;
            }
            Reads::Type(query) => {
                let dt = (query.definition)(&mut types);
                let keys = deserialize_keys(&types, &dt).map_err(|source| Error::Serde {
                    path: route.path.to_string(),
                    type_name: query.type_name,
                    source: Box::new(source),
                })?;
                if let Some(reason) = keys.open.first() {
                    return Ok(Status::Untouched(format!(
                        "`{}` may read keys it does not list: {reason}",
                        query.type_name
                    )));
                }
                if keys.deny_unknown_fields {
                    return Ok(Status::Untouched(format!(
                        "`{}` denies unknown fields, so dropping one would turn a 400 into a 200",
                        query.type_name
                    )));
                }
                check_against_serde(route, query, &keys)?;

                filter.single_valued &= profile.single_valued;
                for key in &keys.keys {
                    filter.single_valued &= key.value == ValueKind::Single;
                    filter.names.insert(key.name.clone());
                    filter.names.extend(key.aliases.iter().cloned());
                }
            }
        }
        filter.ignore_case |= profile.ignore_case;
        filter
            .passthrough
            .extend(profile.passthrough.iter().cloned());
        filter.sources.push(profile.name.to_string());
    }

    if filter.names.contains("") {
        return Ok(Status::Untouched(
            "a key is renamed to the empty string".to_string(),
        ));
    }
    if filter.names.len() > MAX_KEYS {
        return Ok(Status::Untouched(format!(
            "its profiles read {} keys, more than {MAX_KEYS}",
            filter.names.len()
        )));
    }
    Ok(Status::Filter(filter))
}

/// Compares the keys the type graph shows with the ones serde reads.
fn check_against_serde(
    route: &Route,
    query: &QueryType,
    keys: &DeserializeKeys,
) -> Result<(), Error> {
    let flattened = keys.keys.iter().any(|key| !key.through.is_empty());
    match (query.probe)() {
        Probed::Struct(fields) => {
            let serde: BTreeSet<&str> = fields.iter().copied().collect();
            let specta: BTreeSet<&str> = keys
                .keys
                .iter()
                .flat_map(|key| {
                    iter::once(key.name.as_str()).chain(key.aliases.iter().map(String::as_str))
                })
                .collect();
            if serde == specta {
                return Ok(());
            }
            Err(Error::KeyMismatch {
                path: route.path.to_string(),
                type_name: query.type_name,
                serde_only: serde
                    .difference(&specta)
                    .map(|key| key.to_string())
                    .collect(),
                specta_only: specta
                    .difference(&serde)
                    .map(|key| key.to_string())
                    .collect(),
            })
        }
        Probed::Map if flattened => Ok(()),
        Probed::Map => Err(Error::ShapeMismatch {
            path: route.path.to_string(),
            type_name: query.type_name,
            serde_reads: "a map",
        }),
        Probed::Other => Err(Error::ShapeMismatch {
            path: route.path.to_string(),
            type_name: query.type_name,
            serde_reads: "something other than a struct",
        }),
    }
}
