//! A plugin's settings as its form keeps them (`settingsDrafts.ts`): what each field starts from,
//! which secrets may be cleared, and the JSON Merge Patch a save sends, only what changed.
//! `spec/plugin_settings_vectors.json` holds both clients to the same.
//!
//! A secret is never read back, so an empty secret field says nothing of the value kept: it is
//! left as it is unless the form is asked to clear it, and a line of text emptied is nothing
//! again ([`text_draft`]), as a field never touched is.

use aspen_client_api::{ChoiceOption, SettingField};
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What a setting holds, and its bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind<'a> {
    Boolean,
    Integer {
        min: Option<i64>,
        max: Option<i64>,
    },
    /// One line, at most `max_length` characters (1,000 when `None`).
    Text {
        max_length: Option<i32>,
    },
    LongText {
        max_length: Option<i32>,
    },
    /// Lines of text, one entry each.
    TextList {
        max_items: Option<i32>,
    },
    Choice {
        options: &'a [ChoiceOption],
    },
    /// One of the community's roles; community settings only, as the next three are.
    Role,
    RoleList {
        max_items: Option<i32>,
    },
    /// One of the community's channels.
    Channel,
    ChannelList {
        max_items: Option<i32>,
    },
}

/// One setting a plugin declares, as the form reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field<'a> {
    pub name: &'a str,
    /// A key of the plugin's messages naming it.
    pub label: &'a str,
    /// A key of the plugin's messages saying more.
    pub description: Option<&'a str>,
    pub default: Option<&'a Value>,
    pub required: bool,
    /// For a line of text: never read back, only replaced.
    pub secret: bool,
    pub kind: Kind<'a>,
}

impl<'a> Field<'a> {
    pub fn of(field: &'a SettingField) -> Field<'a> {
        // Every variant carries the same common fields, and its own bounds.
        macro_rules! common {
            ($kind:expr, $default:expr, $description:expr, $label:expr, $name:expr, $required:expr, $secret:expr) => {
                Field {
                    name: $name,
                    label: $label,
                    description: $description.as_deref(),
                    default: $default.as_ref(),
                    required: $required.unwrap_or(false),
                    secret: $secret.unwrap_or(false),
                    kind: $kind,
                }
            };
        }
        match field {
            SettingField::Variant0 {
                default,
                description,
                label,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::Boolean,
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant1 {
                default,
                description,
                label,
                max,
                min,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::Integer {
                    min: *min,
                    max: *max
                },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant2 {
                default,
                description,
                label,
                max_length,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::Text {
                    max_length: *max_length
                },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant3 {
                default,
                description,
                label,
                max_length,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::LongText {
                    max_length: *max_length
                },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant4 {
                default,
                description,
                label,
                max_items,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::TextList {
                    max_items: *max_items
                },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant5 {
                default,
                description,
                label,
                name,
                options,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::Choice { options },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant6 {
                default,
                description,
                label,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::Role,
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant7 {
                default,
                description,
                label,
                max_items,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::RoleList {
                    max_items: *max_items
                },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant8 {
                default,
                description,
                label,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::Channel,
                default,
                description,
                label,
                name,
                required,
                secret
            ),
            SettingField::Variant9 {
                default,
                description,
                label,
                max_items,
                name,
                required,
                secret,
                type_: _,
            } => common!(
                Kind::ChannelList {
                    max_items: *max_items
                },
                default,
                description,
                label,
                name,
                required,
                secret
            ),
        }
    }

    /// Whether it names the community's own roles or channels, which only a community's
    /// settings offer.
    pub fn of_community(&self) -> bool {
        match self.kind {
            Kind::Role | Kind::RoleList { .. } | Kind::Channel | Kind::ChannelList { .. } => true,
            Kind::Boolean
            | Kind::Integer { .. }
            | Kind::Text { .. }
            | Kind::LongText { .. }
            | Kind::TextList { .. }
            | Kind::Choice { .. } => false,
        }
    }
}

/// A setting's value as its form holds it, before it becomes what the server takes.
#[derive(Debug, Clone, PartialEq)]
pub enum Draft {
    /// Nothing in the field: for a secret, which is never read back, that says nothing of the
    /// value kept.
    Nothing,
    Text(String),
    Flag(bool),
    Number(Number),
    List(Vec<String>),
}

/// What the form starts `field` from: the value set, its default, or nothing.
pub fn initial(field: &Field, values: &Map<String, Value>) -> Draft {
    let value = values
        .get(field.name)
        .filter(|value| !value.is_null())
        .or(field.default)
        .filter(|value| !value.is_null());
    match field.kind {
        Kind::Boolean => Draft::Flag(value == Some(&Value::Bool(true))),
        Kind::Integer { .. } => match value {
            Some(Value::Number(number)) => Draft::Number(number.clone()),
            _ => Draft::Nothing,
        },
        Kind::TextList { .. } | Kind::RoleList { .. } | Kind::ChannelList { .. } => {
            Draft::List(match value {
                Some(Value::Array(entries)) => entries
                    .iter()
                    .filter_map(|entry| entry.as_str().map(str::to_owned))
                    .collect(),
                _ => Vec::new(),
            })
        }
        Kind::Text { .. }
        | Kind::LongText { .. }
        | Kind::Choice { .. }
        | Kind::Role
        | Kind::Channel => match value {
            Some(Value::String(text)) => Draft::Text(text.clone()),
            _ => Draft::Nothing,
        },
    }
}

/// A line of text as its draft: nothing once it is empty, so a field typed in and emptied again
/// is as it was before it was touched.
pub fn text_draft(text: &str) -> Draft {
    if text.is_empty() {
        Draft::Nothing
    } else {
        Draft::Text(text.to_owned())
    }
}

/// Lines typed in a field of several (`longText`, kept whole, or `textList`, an entry a line).
pub fn lines_draft(field: &Field, text: &str) -> Draft {
    match field.kind {
        Kind::TextList { .. } => Draft::List(text.split('\n').map(str::to_owned).collect()),
        Kind::Boolean
        | Kind::Integer { .. }
        | Kind::Text { .. }
        | Kind::LongText { .. }
        | Kind::Choice { .. }
        | Kind::Role
        | Kind::RoleList { .. }
        | Kind::Channel
        | Kind::ChannelList { .. } => Draft::Text(text.to_owned()),
    }
}

/// What the server takes for `draft`: `null` restores the setting's default.
fn wire(field: &Field, draft: &Draft) -> Value {
    match draft {
        Draft::Nothing => Value::Null,
        Draft::List(lines) => match field.kind {
            Kind::TextList { .. } => Value::Array(
                lines
                    .iter()
                    .map(|line| line.trim())
                    .filter(|line| !line.is_empty())
                    .map(|line| Value::String(line.to_owned()))
                    .collect(),
            ),
            Kind::Boolean
            | Kind::Integer { .. }
            | Kind::Text { .. }
            | Kind::LongText { .. }
            | Kind::Choice { .. }
            | Kind::Role
            | Kind::RoleList { .. }
            | Kind::Channel
            | Kind::ChannelList { .. } => {
                Value::Array(lines.iter().cloned().map(Value::String).collect())
            }
        },
        Draft::Text(text) if text.is_empty() && !matches!(field.kind, Kind::LongText { .. }) => {
            Value::Null
        }
        Draft::Text(text) => Value::String(text.clone()),
        Draft::Flag(flag) => Value::Bool(*flag),
        Draft::Number(number) => Value::Number(number.clone()),
    }
}

/// Whether `field` is a secret that can be cleared: one with a value kept, which the plugin does
/// not require (the server refuses to leave a required setting without one).
pub fn clearable(field: &Field, secret_set: bool) -> bool {
    matches!(field.kind, Kind::Text { .. }) && field.secret && secret_set && !field.required
}

/// A plugin's settings form: each field's draft, and the secrets to clear on saving.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Form {
    drafts: BTreeMap<String, Draft>,
    clearing: BTreeSet<String>,
}

impl Form {
    /// The form for `fields`, starting from `values` (the settings set, without their secrets).
    pub fn new(fields: &[Field], values: &Map<String, Value>) -> Form {
        Form {
            drafts: fields
                .iter()
                .map(|field| (field.name.to_owned(), initial(field, values)))
                .collect(),
            clearing: BTreeSet::new(),
        }
    }

    pub fn draft(&self, name: &str) -> &Draft {
        self.drafts.get(name).unwrap_or(&Draft::Nothing)
    }

    /// Sets a field's draft. A value typed replaces the one kept, so there is then nothing left
    /// to clear.
    pub fn set(&mut self, name: &str, draft: Draft) {
        if draft != Draft::Nothing {
            self.clearing.remove(name);
        }
        self.drafts.insert(name.to_owned(), draft);
    }

    /// Whether the secret kept for `name` is to be cleared on saving.
    pub fn clearing(&self, name: &str) -> bool {
        self.clearing.contains(name)
    }

    /// Asks for the secret kept for `name` to be cleared on saving, emptying its field, or no
    /// longer.
    pub fn set_clear(&mut self, name: &str, clear: bool) {
        if clear {
            self.clearing.insert(name.to_owned());
            self.drafts.insert(name.to_owned(), Draft::Nothing);
        } else {
            self.clearing.remove(name);
        }
    }

    /// The fields a save would change: those whose draft differs from what the form started from
    /// (`values`), and the secrets to clear.
    pub fn changed<'a>(&self, fields: &[Field<'a>], values: &Map<String, Value>) -> Vec<Field<'a>> {
        fields
            .iter()
            .filter(|field| {
                self.clearing.contains(field.name)
                    || *self.draft(field.name) != initial(field, values)
            })
            .copied()
            .collect()
    }

    /// The patch that saves `changed`: each as the server takes it, a cleared secret as `null`.
    pub fn patch(&self, changed: &[Field]) -> Map<String, Value> {
        changed
            .iter()
            .map(|field| {
                let value = if self.clearing.contains(field.name) {
                    Value::Null
                } else {
                    wire(field, self.draft(field.name))
                };
                (field.name.to_owned(), value)
            })
            .collect()
    }

    /// After a save: a secret saved is not read back, so its field starts over, empty, and
    /// nothing is left to clear.
    pub fn saved(&mut self, fields: &[Field]) {
        self.clearing.clear();
        for field in fields.iter().filter(|field| field.secret) {
            self.drafts.insert(field.name.to_owned(), Draft::Nothing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors {
        fields: Vec<SettingField>,
        initial: Vec<Initial>,
        clearable: Vec<Clearable>,
        saves: Vec<Save>,
    }

    #[derive(Deserialize)]
    struct Initial {
        name: String,
        field: String,
        values: Map<String, Value>,
        draft: Value,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Clearable {
        name: String,
        field: String,
        secret_set: bool,
        clearable: bool,
    }

    #[derive(Deserialize)]
    struct Save {
        name: String,
        values: Map<String, Value>,
        edits: Vec<Edit>,
        clearing: Vec<String>,
        patch: Map<String, Value>,
    }

    #[derive(Deserialize)]
    struct Edit {
        field: String,
        typed: Option<String>,
        lines: Option<String>,
        #[serde(default, deserialize_with = "some")]
        draft: Option<Value>,
    }

    /// Tells an edit's `"draft": null` (nothing) from one with no draft.
    fn some<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
        Value::deserialize(deserializer).map(Some)
    }

    /// A draft as the vectors write it, the TypeScript client's value of the same.
    fn draft_of(value: &Value) -> Draft {
        match value {
            Value::Null => Draft::Nothing,
            Value::Bool(flag) => Draft::Flag(*flag),
            Value::Number(number) => Draft::Number(number.clone()),
            Value::String(text) => Draft::Text(text.clone()),
            Value::Array(entries) => Draft::List(
                entries
                    .iter()
                    .map(|entry| entry.as_str().unwrap().to_owned())
                    .collect(),
            ),
            Value::Object(_) => panic!("no draft is an object"),
        }
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!(
            "../../../../../spec/plugin_settings_vectors.json"
        ))
        .unwrap()
    }

    #[test]
    fn settings_pass_the_shared_vectors() {
        let vectors = vectors();
        let fields: Vec<Field> = vectors.fields.iter().map(Field::of).collect();
        let field = |name: &str| *fields.iter().find(|field| field.name == name).unwrap();
        for case in &vectors.initial {
            assert_eq!(
                initial(&field(&case.field), &case.values),
                draft_of(&case.draft),
                "starts {}",
                case.name
            );
        }
        for case in &vectors.clearable {
            assert_eq!(
                clearable(&field(&case.field), case.secret_set),
                case.clearable,
                "offers clearing {}",
                case.name
            );
        }
        for case in &vectors.saves {
            let mut form = Form::new(&fields, &case.values);
            for edit in &case.edits {
                let draft = match (&edit.typed, &edit.lines, &edit.draft) {
                    (Some(typed), None, None) => text_draft(typed),
                    (None, Some(lines), None) => lines_draft(&field(&edit.field), lines),
                    (None, None, Some(draft)) => draft_of(draft),
                    _ => panic!("an edit is one of typed, lines, and draft: {}", case.name),
                };
                // Set as the vectors' drafts are, without the release typing gives a cleared
                // secret: `clearing` is applied after.
                form.drafts.insert(edit.field.clone(), draft);
            }
            for name in &case.clearing {
                form.clearing.insert(name.clone());
            }
            let changed = form.changed(&fields, &case.values);
            assert_eq!(form.patch(&changed), case.patch, "{}", case.name);
        }
    }

    #[test]
    fn typing_a_secret_releases_its_clearing_and_a_save_empties_it() {
        let vectors = vectors();
        let fields: Vec<Field> = vectors.fields.iter().map(Field::of).collect();
        let mut form = Form::new(&fields, &Map::new());
        form.set_clear("key", true);
        assert!(form.clearing("key"));
        form.set("key", text_draft("new"));
        assert!(!form.clearing("key"));
        assert_eq!(
            form.patch(&form.changed(&fields, &Map::new())),
            Map::from_iter([("key".to_owned(), Value::String("new".to_owned()))])
        );
        form.saved(&fields);
        assert_eq!(*form.draft("key"), Draft::Nothing);
        assert!(form.changed(&fields, &Map::new()).is_empty());
    }
}
