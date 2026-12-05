/*! the diff of what the project wants against what the lockfile knows.
the plan holds no network call, so `rebar plan` and the tests run offline. */

use crate::lock::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// one item the project wants: a file, a pass, or a product.
#[derive(Debug, Clone, PartialEq)]
pub struct Desired {
    pub key: String,
    pub kind: String,
    pub hash: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// the hash matches the lock: nothing to send.
    Keep { id: u64 },
    /// nothing on Roblox yet: create it.
    Create,
    /// the content changed: send it to the same ID, as a new version.
    Update { id: u64 },
    /** the content changed, and `id` cannot take a new version: its kind has
    no content update, or another path shares the ID. rebar creates a new
    asset and leaves `id` as it is on Roblox. */
    Replace { id: u64 },
    /// the same bytes moved from `from`: keep the ID, send nothing.
    Rename { from: String, id: u64 },
    /// the same bytes as `of`, which is on Roblox already: share its ID.
    Reuse { of: String, id: u64 },
    /// in the lock, and gone from the project.
    Remove { id: u64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub key: String,
    pub kind: String,
    pub hash: String,
    pub size: Option<u64>,
    pub action: Action,
}

impl Step {
    pub fn changes(&self) -> bool {
        !matches!(self.action, Action::Keep { .. })
    }
}

/** the steps that take `known` to `desired`, sorted by key, with removals
last. `updatable` says whether a kind takes a new version of its content. */
pub fn diff(
    desired: &[Desired],
    known: &BTreeMap<String, Entry>,
    updatable: impl Fn(&str) -> bool,
) -> Vec<Step> {
    let wanted: BTreeSet<&str> = desired.iter().map(|item| item.key.as_str()).collect();
    // entries whose path is gone: a new path with the same bytes renames one of them
    let mut gone: Vec<(&String, &Entry)> = known
        .iter()
        .filter(|(key, _)| !wanted.contains(key.as_str()))
        .collect();

    let mut steps = Vec::with_capacity(desired.len());
    for item in desired {
        let action = match known.get(&item.key) {
            Some(entry) if entry.hash == item.hash && entry.kind == item.kind => {
                Action::Keep { id: entry.id }
            }
            Some(entry) if entry.kind == item.kind && updatable(&item.kind) => {
                Action::Update { id: entry.id }
            }
            Some(entry) => Action::Replace { id: entry.id },
            None => {
                let same = |entry: &Entry| entry.hash == item.hash && entry.kind == item.kind;
                if let Some(index) = gone.iter().position(|(_, entry)| same(entry)) {
                    let (from, entry) = gone.remove(index);
                    Action::Rename {
                        from: from.clone(),
                        id: entry.id,
                    }
                } else if let Some((of, entry)) = known
                    .iter()
                    .find(|(key, entry)| wanted.contains(key.as_str()) && same(entry))
                {
                    Action::Reuse {
                        of: of.clone(),
                        id: entry.id,
                    }
                } else {
                    Action::Create
                }
            }
        };
        steps.push(Step {
            key: item.key.clone(),
            kind: item.kind.clone(),
            hash: item.hash.clone(),
            size: item.size,
            action,
        });
    }

    /* a new version of a shared ID changes every path that uses it, and
    only one of them changed. the changed one gets its own asset. */
    let mut users: BTreeMap<u64, usize> = BTreeMap::new();
    for step in &steps {
        if let Some(id) = step.id() {
            *users.entry(id).or_default() += 1;
        }
    }
    for step in &mut steps {
        if let Action::Update { id } = step.action
            && users[&id] > 1
        {
            step.action = Action::Replace { id };
        }
    }

    for (key, entry) in gone {
        steps.push(Step {
            key: key.clone(),
            kind: entry.kind.clone(),
            hash: entry.hash.clone(),
            size: entry.size,
            action: Action::Remove { id: entry.id },
        });
    }
    steps
}

impl Step {
    /// the Roblox ID this step keeps using after it runs, if it has one yet.
    pub fn id(&self) -> Option<u64> {
        match self.action {
            Action::Keep { id }
            | Action::Update { id }
            | Action::Rename { id, .. }
            | Action::Reuse { id, .. } => Some(id),
            Action::Create | Action::Replace { .. } | Action::Remove { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(key: &str, hash: &str) -> Desired {
        Desired {
            key: key.into(),
            kind: "image".into(),
            hash: hash.into(),
            size: Some(1),
        }
    }

    fn entry(id: u64, hash: &str) -> Entry {
        Entry {
            id,
            kind: "image".into(),
            hash: hash.into(),
            size: Some(1),
        }
    }

    fn actions(steps: &[Step]) -> Vec<(&str, Action)> {
        steps
            .iter()
            .map(|s| (s.key.as_str(), s.action.clone()))
            .collect()
    }

    #[test]
    fn keep_update_create_and_remove() {
        let known = BTreeMap::from([
            ("a.png".to_string(), entry(1, "h1")),
            ("b.png".to_string(), entry(2, "h2")),
            ("old.png".to_string(), entry(3, "h3")),
        ]);
        let steps = diff(
            &[
                want("a.png", "h1"),
                want("b.png", "h2b"),
                want("c.png", "h4"),
            ],
            &known,
            |_| true,
        );
        assert_eq!(
            actions(&steps),
            vec![
                ("a.png", Action::Keep { id: 1 }),
                ("b.png", Action::Update { id: 2 }),
                ("c.png", Action::Create),
                ("old.png", Action::Remove { id: 3 }),
            ]
        );
    }

    #[test]
    fn same_bytes_at_a_new_path_is_a_rename() {
        let known = BTreeMap::from([("old/a.png".to_string(), entry(7, "h"))]);
        let steps = diff(&[want("new/a.png", "h")], &known, |_| true);
        assert_eq!(
            actions(&steps),
            vec![(
                "new/a.png",
                Action::Rename {
                    from: "old/a.png".into(),
                    id: 7
                }
            )]
        );
    }

    #[test]
    fn a_copy_of_a_kept_file_reuses_its_id() {
        let known = BTreeMap::from([("a.png".to_string(), entry(7, "h"))]);
        let steps = diff(&[want("a.png", "h"), want("copy.png", "h")], &known, |_| {
            true
        });
        assert_eq!(
            steps[1].action,
            Action::Reuse {
                of: "a.png".into(),
                id: 7
            }
        );
    }

    #[test]
    fn a_kind_without_versions_is_replaced() {
        let known = BTreeMap::from([("a.png".to_string(), entry(1, "h1"))]);
        let steps = diff(&[want("a.png", "h2")], &known, |_| false);
        assert_eq!(steps[0].action, Action::Replace { id: 1 });
    }

    #[test]
    fn a_shared_id_is_never_given_a_new_version() {
        // both paths hold id 1; a.png changed, b.png did not
        let known = BTreeMap::from([
            ("a.png".to_string(), entry(1, "h")),
            ("b.png".to_string(), entry(1, "h")),
        ]);
        let steps = diff(&[want("a.png", "new"), want("b.png", "h")], &known, |_| {
            true
        });
        assert_eq!(steps[0].action, Action::Replace { id: 1 });
        assert_eq!(steps[1].action, Action::Keep { id: 1 });
    }
}
