/*! the Assets API v1. a create or an update answers with an operation,
and the asset ID or the new version arrives when the operation is done. */

use super::{Client, CloudError, Multipart};
use crate::config::Creator;
use crate::scan::Kind;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// how long one upload may take to process before rebar gives up on it.
const POLL_LIMIT: Duration = Duration::from_secs(600);

/** whether a kind takes new content at its ID. the API reference allows
it for Models; the update guide names `.fbx` only. sync tries PATCH for
every model and uploads a new asset when Roblox refuses it. */
pub fn updatable(kind: Kind) -> bool {
    kind == Kind::Model
}

/// one file to send.
pub struct Upload<'a> {
    pub kind: Kind,
    /// the file name, also the display name on Roblox.
    pub name: &'a str,
    pub description: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
}

/// an upload that is done.
#[derive(Debug, Clone, PartialEq)]
pub struct Uploaded {
    pub id: u64,
    /// `Approved`, `Reviewing` or `Rejected`.
    pub moderation: Option<String>,
}

fn context(creator: Creator, expected_price: Option<u64>) -> Value {
    let creator = match creator {
        Creator::User(id) => json!({ "userId": id.to_string() }),
        Creator::Group(id) => json!({ "groupId": id.to_string() }),
    };
    let mut context = json!({ "creator": creator });
    if let Some(price) = expected_price {
        context["expectedPrice"] = json!(price);
    }
    context
}

/// creates a new asset and waits until Roblox has processed it.
pub fn create(
    client: &Client,
    upload: &Upload,
    creator: Creator,
    expected_price: Option<u64>,
) -> Result<Uploaded, CloudError> {
    let request = json!({
        "assetType": upload.kind.asset_type(),
        "displayName": display_name(upload.name),
        "description": upload.description,
        "creationContext": context(creator, expected_price),
    });
    let form = Multipart::new().json("request", &request).file(
        "fileContent",
        upload.name,
        upload.mime,
        upload.bytes,
    );
    let operation = client.multipart("POST", "/assets/v1/assets", &form)?;
    finish(client, operation, upload.name)
}

/** sends new content to an existing asset with PATCH. Roblox keeps the ID
and adds a version, so every place that uses the asset gets the new content
and no old copy is left to clean up. only a kind for which [`updatable`] is
true takes this. */
pub fn update(
    client: &Client,
    id: u64,
    upload: &Upload,
    creator: Option<Creator>,
    expected_price: Option<u64>,
) -> Result<Uploaded, CloudError> {
    // the body of the documented example, with the creator when the config has one
    let mut request = json!({
        "assetType": upload.kind.asset_type(),
        "assetId": id.to_string(),
    });
    if let Some(creator) = creator {
        request["creationContext"] = context(creator, expected_price);
    }
    let form = Multipart::new().json("request", &request).file(
        "fileContent",
        upload.name,
        upload.mime,
        upload.bytes,
    );
    let operation = client.multipart("PATCH", &format!("/assets/v1/assets/{id}"), &form)?;
    let mut done = finish(client, operation, upload.name)?;
    // an update answers with the asset, whose ID may not repeat in the operation
    if done.id == 0 {
        done.id = id;
    }
    Ok(done)
}

/** whether Roblox archives a kind. it answers 400 for the others: "Only
Audio, Decal, MeshPart, and Video assets can be archived." rebar uploads
no Decal or MeshPart. */
pub fn archivable(kind: Kind) -> bool {
    matches!(kind, Kind::Audio | Kind::Video)
}

/** archives an asset: it leaves the website and stops loading in
experiences. Open Cloud has no DELETE for assets; this is the nearest call,
and `restore` undoes it. */
pub fn archive(client: &Client, id: u64) -> Result<(), CloudError> {
    client.post_json(&format!("/assets/v1/assets/{id}:archive"), &json!({}))?;
    Ok(())
}

pub fn restore(client: &Client, id: u64) -> Result<(), CloudError> {
    client.post_json(&format!("/assets/v1/assets/{id}:restore"), &json!({}))?;
    Ok(())
}

/// polls an operation with a doubling delay until it is done.
fn finish(client: &Client, mut operation: Value, name: &str) -> Result<Uploaded, CloudError> {
    let started = Instant::now();
    let mut delay = Duration::from_millis(500);
    loop {
        if operation.get("done").and_then(Value::as_bool) == Some(true) {
            return outcome(&operation, name);
        }
        // an answer that is the asset itself, not an operation
        if operation.get("assetId").is_some() && operation.get("operationId").is_none() {
            return outcome(&json!({ "done": true, "response": operation }), name);
        }
        let path = match (
            operation.get("path").and_then(Value::as_str),
            operation.get("operationId").and_then(Value::as_str),
        ) {
            (Some(path), _) => path.to_string(),
            (None, Some(id)) => format!("operations/{id}"),
            (None, None) => {
                return Err(CloudError::Response(format!(
                    "no operation path in {operation}"
                )));
            }
        };
        if started.elapsed() > POLL_LIMIT {
            return Err(CloudError::Timeout {
                path: name.to_string(),
                seconds: POLL_LIMIT.as_secs(),
            });
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(15));
        operation = client.get(&format!("/assets/v1/{path}"))?;
    }
}

fn outcome(operation: &Value, name: &str) -> Result<Uploaded, CloudError> {
    if let Some(error) = operation.get("error").filter(|error| !error.is_null()) {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| error.to_string(), str::to_string);
        return Err(CloudError::Operation {
            path: name.to_string(),
            message,
        });
    }
    let response = operation.get("response").cloned().unwrap_or(Value::Null);
    let id = match response.get("assetId") {
        Some(Value::String(id)) => id.parse().unwrap_or(0),
        Some(Value::Number(id)) => id.as_u64().unwrap_or(0),
        _ => 0,
    };
    let moderation = response
        .pointer("/moderationResult/moderationState")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(Uploaded { id, moderation })
}

/// the display name Roblox shows: the file name, at most 50 characters.
pub fn display_name(name: &str) -> String {
    let count = name.chars().count();
    name.chars().skip(count.saturating_sub(50)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_done_operation_gives_the_id_and_the_moderation() {
        let operation = json!({
            "path": "operations/abc",
            "done": true,
            "response": {
                "assetId": "2205400862",
                "moderationResult": { "moderationState": "Approved" }
            }
        });
        assert_eq!(
            outcome(&operation, "a.png").unwrap(),
            Uploaded {
                id: 2205400862,
                moderation: Some("Approved".into())
            }
        );
    }

    #[test]
    fn a_failed_operation_is_an_error() {
        let operation =
            json!({ "done": true, "error": { "code": "INVALID_ARGUMENT", "message": "bad file" } });
        let error = outcome(&operation, "a.png").unwrap_err();
        assert_eq!(error.to_string(), "the upload of a.png failed: bad file");
    }

    #[test]
    fn display_names_keep_the_last_50_characters() {
        let long = format!("{}é.png", "x".repeat(60));
        let name = display_name(&long);
        assert_eq!(name.chars().count(), 50);
        assert!(name.ends_with("é.png"));
    }

    #[test]
    fn only_models_take_new_versions() {
        assert!(updatable(Kind::Model));
        assert!(!updatable(Kind::Image));
        assert!(!updatable(Kind::Audio));
    }
}
