/*! where the Open Cloud API key comes from. the order is the environment,
then `.env` in the project, then the OS keychain, and at each level the key
for this environment wins over the shared one. rebar never takes the key as
a flag, since a flag stays in the shell history. */

use std::path::Path;

const SERVICE: &str = "rebar";

/// the variable that holds the key of `env`, such as `REBAR_API_KEY_PROD`.
fn variable(env: &str) -> String {
    let suffix: String = env
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("REBAR_API_KEY_{suffix}")
}

/// the keychain account of `env`, or of every environment.
fn account(env: Option<&str>) -> String {
    match env {
        Some(env) => format!("api-key-{env}"),
        None => "api-key".to_string(),
    }
}

/// the key for `env`, and a few words on where it came from.
pub fn resolve(project: &Path, env: &str) -> Option<(String, String)> {
    let names = [variable(env), "REBAR_API_KEY".to_string()];
    for name in &names {
        if let Some(key) = std::env::var(name)
            .ok()
            .filter(|key| !key.trim().is_empty())
        {
            return Some((key.trim().to_string(), format!("${name}")));
        }
    }
    if let Ok(entries) = dotenvy::from_path_iter(project.join(".env")) {
        let entries: Vec<(String, String)> = entries.flatten().collect();
        for name in &names {
            if let Some((_, key)) = entries
                .iter()
                .find(|(found, key)| found == name && !key.trim().is_empty())
            {
                return Some((key.trim().to_string(), format!("{name} in .env")));
            }
        }
    }
    for account in [account(Some(env)), account(None)] {
        if let Ok(key) =
            keyring::Entry::new(SERVICE, &account).and_then(|entry| entry.get_password())
        {
            return Some((key, format!("the OS keychain ({account})")));
        }
    }
    None
}

/// the error when no key is found, with each place that rebar looked.
pub fn missing(env: &str) -> String {
    format!(
        "No Open Cloud API key for {env}; run `rebar login`, or set {} or REBAR_API_KEY (in the shell or in .env)",
        variable(env)
    )
}

pub fn store(env: Option<&str>, key: &str) -> Result<String, String> {
    let account = account(env);
    keyring::Entry::new(SERVICE, &account)
        .and_then(|entry| entry.set_password(key))
        .map(|()| account)
        .map_err(|error| format!("could not write to the OS keychain: {error}"))
}

pub fn forget(env: Option<&str>) -> Result<bool, String> {
    let account = account(env);
    match keyring::Entry::new(SERVICE, &account).and_then(|entry| entry.delete_credential()) {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(error) => Err(format!("could not change the OS keychain: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_environment_has_its_own_variable() {
        assert_eq!(variable("prod"), "REBAR_API_KEY_PROD");
        assert_eq!(variable("staging-2"), "REBAR_API_KEY_STAGING_2");
    }
}
