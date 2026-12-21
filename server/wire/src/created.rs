//! What an entity's `create` event carries when its `message_gen` source names
//! `create_included`: the record, and beside it the related records a reader needs to show it,
//! as a REST read of it sideloads them under `included`.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::ops::Deref;

/// A record as its `create` event announces it, with `included` beside its fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Created<R, I: Default> {
    #[serde(flatten)]
    pub record: R,
    #[serde(default)]
    pub included: I,
}

/// The record's own schema with `included` beside it, so the record keeps its name in the schema
/// and the code generated from it (`Message & { included?: … }`), as a derive, which writes the
/// flattened fields out afresh, would not.
impl<R: JsonSchema, I: JsonSchema + Default> JsonSchema for Created<R, I> {
    fn schema_name() -> Cow<'static, str> {
        format!("{}Created", R::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let record = generator.subschema_for::<R>();
        let mut included = generator.subschema_for::<I>();
        included.insert(
            "description".into(),
            "The records the new record names that its readers need to show it, keyed by \
             record type as a REST read's `included` is. Absent from a deployment that predates \
             it."
            .into(),
        );
        json_schema!({
            "allOf": [record, {"type": "object", "properties": {"included": included}}]
        })
    }
}

impl<R, I: Default> Deref for Created<R, I> {
    type Target = R;

    fn deref(&self) -> &R {
        &self.record
    }
}

/// A record with nothing beside it: what a deployment that predates `included` announces.
impl<R, I: Default> From<R> for Created<R, I> {
    fn from(record: R) -> Self {
        Created {
            record,
            included: I::default(),
        }
    }
}
