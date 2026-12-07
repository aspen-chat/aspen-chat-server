//! The schema documents the API server makes: `openapi.yaml`, `event_schema.json`, and
//! `federation_schema.json`, which `--gen-openapi-schema` writes and `api::meta` serves.

use crate::{event_stream, openapi};
use aspen_app as app;
use schemars::schema_for;
use std::fs;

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
