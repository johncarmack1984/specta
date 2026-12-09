//! Decides, route by route, which query keys the generated VCL keeps.

use std::{collections::BTreeSet, iter};

use specta::Types;
use specta_serde::{DeserializeKeys, ValueKind, deserialize_keys};

use crate::{
    Error,
    probe::Probed,
    route::{QueryType, Route},
    template::Template,
};

/// The most keys one route may keep. More would make the pattern long enough
/// to need its own review.
const MAX_KEYS: usize = 64;

/// What the generated VCL does with one route.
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
    /// The query types the keys come from.
    pub(crate) types: Vec<&'static str>,
    /// Every key and alias the types read.
    pub(crate) names: BTreeSet<String>,
    /// Whether every key takes a single value.
    pub(crate) single_valued: bool,
}

impl Filter {
    fn absorb(&mut self, other: &Self) {
        for type_name in &other.types {
            if !self.types.contains(type_name) {
                self.types.push(type_name);
            }
        }
        self.names.extend(other.names.iter().cloned());
        self.single_valued &= other.single_valued;
    }
}

/// Plans every route, in the order the generated VCL tests them.
pub(crate) fn plan(routes: &[Route]) -> Result<Vec<RoutePlan<'_>>, Error> {
    let mut plans: Vec<RoutePlan<'_>> = Vec::with_capacity(routes.len());
    for route in routes {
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

    // A URL two templates both match goes to whichever branch the VCL tests
    // first, so each route keeps the keys of every route it overlaps, and
    // stays untouched when one of them is untouched for its own reasons.
    let statuses: Vec<Status> = plans
        .iter()
        .enumerate()
        .map(|(index, plan)| {
            let Status::Filter(mine) = &plan.status else {
                return plan.status.clone();
            };
            let mut filter = mine.clone();
            for (other_index, other) in plans.iter().enumerate() {
                if other_index == index || !plan.template.overlaps(&other.template) {
                    continue;
                }
                match &other.status {
                    Status::Untouched(_) => {
                        return Status::Untouched(format!(
                            "it overlaps `{}`, which is left untouched",
                            other.path
                        ));
                    }
                    Status::Filter(theirs) => filter.absorb(theirs),
                }
            }
            Status::Filter(filter)
        })
        .collect();
    for (plan, status) in plans.iter_mut().zip(statuses) {
        plan.status = status;
    }

    plans.sort_by(|a, b| (a.template.precedence(), a.path).cmp(&(b.template.precedence(), b.path)));
    Ok(plans)
}

/// The route's status from its own query types, before overlaps.
fn own_status(route: &Route) -> Result<Status, Error> {
    if route.queries.is_empty() {
        return Err(Error::MissingQuery {
            path: route.path.to_string(),
        });
    }

    let mut types = Types::default();
    let mut filter = Filter {
        types: Vec::new(),
        names: BTreeSet::new(),
        single_valued: true,
    };
    for query in &route.queries {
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

        for key in &keys.keys {
            filter.single_valued &= key.value == ValueKind::Single;
            filter.names.insert(key.name.clone());
            filter.names.extend(key.aliases.iter().cloned());
        }
        filter.types.push(query.type_name);
    }

    if filter.names.contains("") {
        return Ok(Status::Untouched(
            "a key is renamed to the empty string".to_string(),
        ));
    }
    if filter.names.len() > MAX_KEYS {
        return Ok(Status::Untouched(format!(
            "its types read {} keys, more than {MAX_KEYS}",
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
