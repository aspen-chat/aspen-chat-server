//! The schema documents the API server makes: `openapi.yaml`, `event_schema.json`, and
//! `federation_schema.json`, which `--gen-openapi-schema` writes and `api::meta` serves.

use crate::{event_stream, openapi};
use aspen_app as app;
use schemars::schema_for;
use std::fs;

pub(crate) mod limits;

pub(crate) fn openapi_yaml() -> Result<String, app::Error> {
    Ok(openapi().to_yaml()?)
}

pub(crate) fn event_schema() -> serde_json::Result<String> {
    serde_json::to_string_pretty(&schema_for!(event_stream::EventStreamProtocol))
}

pub(crate) fn federation_schema() -> serde_json::Result<String> {
    serde_json::to_string_pretty(&schema_for!(app::federation::protocol::FederationProtocol))
}

/// Writes every schema file to the working directory and exits the process.
pub fn write_schemas_and_exit() -> Result<(), app::Error> {
    fs::write("openapi.yaml", openapi_yaml()?)?;
    fs::write("federation_schema.json", federation_schema()?)?;
    fs::write("event_schema.json", event_schema()?)?;
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// Whether a property's schema says what it is: a `description` of its own, or on the
    /// member of a `oneOf`/`anyOf`/`allOf` that it wraps (utoipa writes a nullable reference's
    /// description on the reference). A property that is one constant, an enum's tag, is
    /// described by its variant.
    fn described(property: &Value) -> bool {
        let has_description = |schema: &Value| {
            schema["description"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
        };
        !property.is_object()
            || has_description(property)
            || property.get("const").is_some()
            || property["enum"]
                .as_array()
                .is_some_and(|values| values.len() == 1)
            || ["oneOf", "anyOf", "allOf"].iter().any(|key| {
                property[*key]
                    .as_array()
                    .is_some_and(|members| members.iter().any(has_description))
            })
    }

    /// Every property anywhere under `schema` that says nothing of itself, by its path.
    fn undescribed(schema: &Value, path: &str, found: &mut Vec<String>) {
        match schema {
            Value::Object(object) => {
                if let Some(Value::Object(properties)) = object.get("properties") {
                    for (name, property) in properties {
                        if !described(property) {
                            found.push(format!("{path}.{name}"));
                        }
                    }
                }
                for (key, value) in object {
                    undescribed(value, &format!("{path}/{key}"), found);
                }
            }
            Value::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    undescribed(value, &format!("{path}[{index}]"), found);
                }
            }
            _ => {}
        }
    }

    /// The descriptions anywhere under `schema` that name the server's code (`app::report`),
    /// which its readers cannot follow, by their path.
    fn naming_code(schema: &Value, path: &str, found: &mut Vec<String>) {
        match schema {
            Value::Object(object) => {
                if let Some(Value::String(text)) = object.get("description")
                    && names_code(text)
                {
                    found.push(path.to_string());
                }
                for (key, value) in object {
                    naming_code(value, &format!("{path}/{key}"), found);
                }
            }
            Value::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    naming_code(value, &format!("{path}[{index}]"), found);
                }
            }
            _ => {}
        }
    }

    /// Whether `text` holds a path into one of the workspace's crates, as `app::report` or
    /// `crate::held`.
    fn names_code(text: &str) -> bool {
        const CRATES: &[&str] = &[
            "app",
            "api",
            "crate",
            "super",
            "wire",
            "voice_server",
            "voice_client",
            "voice_protocol",
        ];
        text.match_indices("::").any(|(at, _)| {
            let before = &text[..at];
            let word = before
                .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                .map_or(before, |start| &before[start + 1..]);
            CRATES.contains(&word) || word.starts_with("aspen_")
        })
    }

    /// Every property of every schema document a deployment publishes says what it is, since
    /// the documents are what client authors and other deployments read: the OpenAPI document,
    /// and the event stream's, federation's, the voice server's, and the call engine's JSON
    /// Schemas.
    #[test]
    fn every_schema_property_is_described() {
        let openapi: Value =
            serde_json::to_value(crate::openapi()).expect("the OpenAPI document serializes");
        let documents = [
            ("openapi.yaml", openapi),
            (
                "event_schema.json",
                serde_json::from_str(&super::event_schema().unwrap()).unwrap(),
            ),
            (
                "federation_schema.json",
                serde_json::from_str(&super::federation_schema().unwrap()).unwrap(),
            ),
            (
                "voice_signal_schema.json",
                serde_json::from_str(
                    &voice_protocol::signal::VoiceSignalProtocol::schema_document().unwrap(),
                )
                .unwrap(),
            ),
            (
                "call_bridge_schema.json",
                serde_json::from_str(&voice_client::state::CallState::schema_document().unwrap())
                    .unwrap(),
            ),
            // What bots and plugin authors are told to write, as `spec/` publishes it.
            (
                "spec/bot_commands.schema.json",
                serde_json::to_value(schemars::schema_for!(aspen_app::bot_command::CommandList))
                    .unwrap(),
            ),
            (
                "spec/plugin_manifest.schema.json",
                serde_json::to_value(schemars::schema_for!(aspen_app::plugin::manifest::Manifest))
                    .unwrap(),
            ),
        ];
        let mut found = Vec::new();
        let mut code = Vec::new();
        for (name, document) in &documents {
            undescribed(document, name, &mut found);
            // An operation's own prose may name the code that decides it; a schema's is read by
            // client authors alone.
            let schemas = match *name {
                "openapi.yaml" => &document["components"],
                _ => document,
            };
            naming_code(schemas, name, &mut code);
        }
        assert!(
            code.is_empty(),
            "these descriptions name the server's code, which a reader of the schema cannot \
            follow; move the pointer to a `//` comment beneath the `///` text:\n{}",
            code.join("\n")
        );
        assert!(
            found.is_empty(),
            "these properties have no description; give each field a `///` doc comment saying \
            what it is to a reader of the schema:\n{}",
            found.join("\n")
        );
    }
}
