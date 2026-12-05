/*! the preflight. before a plan or a sync does work, rebar asks Roblox
what the API key may do, and says in plain words what is missing. */

use super::{Client, CloudError};
use crate::config::Creator;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Introspection {
    #[serde(default)]
    pub name: String,
    pub authorized_user_id: Option<u64>,
    #[serde(default)]
    pub scopes: Vec<Scope>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub expired: bool,
    // the docs and the release post name the field two ways
    #[serde(alias = "expirationUtcTime")]
    pub expiration_time_utc: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub name: String,
    #[serde(default)]
    pub operations: Vec<String>,
    pub user_ids: Option<Vec<String>>,
    pub group_ids: Option<Vec<String>>,
    pub universe_ids: Option<Vec<String>>,
}

fn yes() -> bool {
    true
}

/// what the key must allow for one run.
#[derive(Debug, Clone, Default)]
pub struct Needs {
    pub creator: Option<Creator>,
    pub assets: bool,
    pub universe: Option<u64>,
    pub passes: bool,
    pub products: bool,
}

/** what Roblox says about `key`. a refusal here is often the IP allowlist
of the key, which the call checks too, so the message says so. */
pub fn introspect(client: &Client, key: &str) -> Result<Introspection, CloudError> {
    let value = client
        .post_json("/api-keys/v1/introspect", &json!({ "apiKey": key }))
        .map_err(|error| match error {
            CloudError::Status { status, message } if status == 400 => CloudError::Status {
                status,
                message: format!("{}. Copy the key again: it looks cut short or has extra characters", message.trim_end_matches('.')),
            },
            CloudError::Status { status, message } if status == 401 || status == 403 => CloudError::Status {
                status,
                message: format!(
                    "{}. If the key has an IP allowlist, add this machine's address (in CI, the runner's) or use 0.0.0.0/0",
                    message.trim_end_matches('.')
                ),
            },
            other => other,
        })?;
    serde_json::from_value(value).map_err(|error| CloudError::Response(error.to_string()))
}

fn has(list: &Option<Vec<String>>, id: u64) -> bool {
    list.as_ref().is_some_and(|ids| {
        ids.iter()
            .any(|entry| entry == "*" || entry == &id.to_string())
    })
}

impl Introspection {
    fn scope(&self, name: &str, operation: &str) -> Option<&Scope> {
        self.scopes
            .iter()
            .find(|scope| scope.name == name && scope.operations.iter().any(|op| op == operation))
    }

    /// each problem with the key for `needs`, as a sentence that says how to fix it.
    pub fn problems(&self, needs: &Needs) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.enabled {
            problems.push(format!(
                "The API key '{}' is disabled; enable it on the Creator Hub",
                self.name
            ));
        }
        if self.expired {
            problems.push(format!(
                "The API key '{}' has expired; make a new one, then run `rebar login`",
                self.name
            ));
        }

        if needs.assets {
            for operation in ["read", "write"] {
                match (self.scope("asset", operation), needs.creator) {
                    (None, _) => problems.push(format!(
                        "The API key lacks asset:{operation}; add the Assets API with Read and Write"
                    )),
                    (Some(scope), Some(Creator::Group(group))) if !has(&scope.group_ids, group) => {
                        problems.push(if scope.group_ids.is_none() {
                            format!(
                                "rebar.toml uploads as group {group}, and this is a user key; make the key under the group's settings on the Creator Hub"
                            )
                        } else {
                            format!("The API key's asset:{operation} does not cover group {group}")
                        });
                    }
                    (Some(scope), Some(Creator::User(user))) if !has(&scope.user_ids, user) => {
                        problems.push(if scope.user_ids.is_none() {
                            format!(
                                "rebar.toml uploads as user {user}, and this is a group key; make a key on your own account or set creator = {{ group = ... }}"
                            )
                        } else {
                            format!("The API key's asset:{operation} does not cover user {user}")
                        });
                    }
                    _ => {}
                }
            }
        }

        for (wanted, scope, label) in [
            (needs.passes, "game-pass", "Game Passes"),
            (needs.products, "developer-product", "Developer Products"),
        ] {
            if !wanted {
                continue;
            }
            for operation in ["read", "write"] {
                match (self.scope(scope, operation), needs.universe) {
                    (None, _) => problems.push(format!(
                        "The API key lacks {scope}:{operation}; add the {label} API with Read and Write"
                    )),
                    (Some(found), Some(universe)) if !has(&found.universe_ids, universe) => problems.push(format!(
                        "The API key's {scope}:{operation} does not include universe {universe}; add the experience to the key's access list"
                    )),
                    _ => {}
                }
            }
        }
        problems
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(json: &str) -> Introspection {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn a_full_key_has_no_problems() {
        let key = key(
            r#"{"name":"ci","authorizedUserId":1,"enabled":true,"expired":false,"expirationUtcTime":"2027-01-01",
            "scopes":[{"name":"asset","operations":["read","write"],"userIds":["*"],"groupIds":["*"]},
                      {"name":"game-pass","operations":["read","write"],"universeIds":["42"]}]}"#,
        );
        let needs = Needs {
            creator: Some(Creator::Group(7)),
            assets: true,
            universe: Some(42),
            passes: true,
            products: false,
        };
        assert_eq!(key.problems(&needs), Vec::<String>::new());
        assert_eq!(key.expiration_time_utc.as_deref(), Some("2027-01-01"));
    }

    #[test]
    fn a_user_key_for_a_group_creator_says_so() {
        let key =
            key(r#"{"scopes":[{"name":"asset","operations":["read","write"],"userIds":["1"]}]}"#);
        let needs = Needs {
            creator: Some(Creator::Group(7)),
            assets: true,
            ..Needs::default()
        };
        let problems = key.problems(&needs);
        assert_eq!(problems.len(), 2);
        assert!(problems[0].contains("this is a user key"), "{problems:?}");
    }

    #[test]
    fn missing_scopes_and_universes_are_named() {
        let key = key(
            r#"{"enabled":false,"expired":true,"scopes":[{"name":"developer-product","operations":["read","write"],"universeIds":["1"]}]}"#,
        );
        let needs = Needs {
            universe: Some(2),
            passes: true,
            products: true,
            ..Needs::default()
        };
        let problems = key.problems(&needs);
        assert!(problems.iter().any(|p| p.contains("disabled")));
        assert!(problems.iter().any(|p| p.contains("expired")));
        assert!(problems.iter().any(|p| p.contains("lacks game-pass:read")));
        assert!(
            problems
                .iter()
                .any(|p| p.contains("does not include universe 2"))
        );
    }
}
