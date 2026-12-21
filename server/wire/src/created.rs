//! What an entity's `create` event carries when its `message_gen` source names
//! `create_included`: the record, and beside it the related records a reader needs to show it,
//! as a REST read of it sideloads them under `included`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::ops::Deref;

/// A record as its `create` event announces it, with `included` beside its fields.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "{R}Created")]
pub struct Created<R, I: Default> {
    #[serde(flatten)]
    pub record: R,
    /// The records the new record names that its readers need to show it, keyed by record type
    /// as a REST read's `included` is. Absent from a deployment that predates it.
    #[serde(default)]
    pub included: I,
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
