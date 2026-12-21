//! What `message_gen` generates, read and written on a small enum of its own.

use message_gen::message_enum_source;
use serde_json::json;

#[message_enum_source]
enum MessageEnumSource {
    Thing {
        #[message_gen(id)]
        id: u32,
        #[message_gen(parent)]
        owner: u32,
        name: String,
        note: Option<String>,
        #[message_gen(permanent)]
        kind: String,
        #[message_gen(server_authoritative)]
        made_by: u32,
        #[message_gen(server_authoritative = "mutable")]
        edited: bool,
        #[message_gen(default)]
        late: bool,
        #[message_gen(default = "create")]
        tags: Vec<String>,
        #[message_gen(secret)]
        password: String,
    },
    #[message_gen(no_commands)]
    Watched {
        #[message_gen(id)]
        id: u32,
        #[message_gen(server_authoritative = "mutable")]
        count: i64,
    },
    #[message_gen(no_create)]
    Lent {
        #[message_gen(id)]
        id: u32,
        #[message_gen(parent)]
        owner: u32,
        #[message_gen(record(serde(skip_serializing_if = "Option::is_none")))]
        until: Option<u32>,
    },
    #[message_gen(no_events)]
    Setting {
        #[message_gen(id)]
        id: u32,
        name: String,
        #[message_gen(updatable)]
        enabled: bool,
        #[message_gen(server_authoritative)]
        changed_by: u32,
        #[message_gen(secret = "updatable")]
        token: String,
        #[message_gen(default = "create", with = "on")]
        shown: bool,
    },
    #[message_gen(no_commands, create_included = "PostIncluded")]
    Post {
        #[message_gen(id)]
        id: u32,
        things: Vec<u32>,
    },
    #[message_gen(custom_event)]
    Happened { what: String },
    #[message_gen(custom_event)]
    Noted {
        about: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        maybe: Option<String>,
    },
}

use request::{ThingCreateRequest, ThingUpdateRequest};

fn on() -> bool {
    true
}

/// What a `Post`'s create event carries beside it.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct PostIncluded {
    things: Vec<String>,
}
use server_event::{ServerEvent, ThingEvent};

fn schema_of<T: utoipa::PartialSchema>() -> serde_json::Value {
    serde_json::to_value(T::schema()).unwrap()
}

fn required_of<T: utoipa::PartialSchema>() -> Vec<String> {
    serde_json::from_value(schema_of::<T>()["required"].clone()).unwrap_or_default()
}

#[test]
fn update_request_tells_absent_from_null() {
    let untouched: ThingUpdateRequest = serde_json::from_value(json!({})).unwrap();
    assert!(untouched.name.is_none() && untouched.note.is_none());
    let cleared: ThingUpdateRequest = serde_json::from_value(json!({ "note": null })).unwrap();
    assert_eq!(cleared.note, Some(None));
    let set: ThingUpdateRequest =
        serde_json::from_value(json!({ "note": "n", "name": "x" })).unwrap();
    assert_eq!(set.note, Some(Some("n".into())));
    assert_eq!(set.name.as_deref(), Some("x"));
}

#[test]
fn non_nullable_field_reads_null_as_absent_and_says_it_is_not_nullable() {
    let request: ThingUpdateRequest = serde_json::from_value(json!({ "name": null })).unwrap();
    assert!(request.name.is_none());
    let schema = schema_of::<ThingUpdateRequest>();
    assert_eq!(schema["properties"]["name"]["type"], json!("string"));
    assert_eq!(
        schema["properties"]["note"]["type"],
        json!(["string", "null"])
    );
    assert!(required_of::<ThingUpdateRequest>().is_empty());
}

#[test]
fn update_request_holds_only_fields_clients_change() {
    let properties = schema_of::<ThingUpdateRequest>()["properties"].clone();
    let mut names: Vec<_> = properties.as_object().unwrap().keys().cloned().collect();
    names.sort();
    assert_eq!(names, ["late", "name", "note", "tags"]);
}

#[test]
fn create_request_holds_client_permanent_and_secret_fields() {
    let properties = schema_of::<ThingCreateRequest>()["properties"].clone();
    let mut names: Vec<_> = properties.as_object().unwrap().keys().cloned().collect();
    names.sort();
    assert_eq!(names, ["kind", "late", "name", "note", "password", "tags"]);
    let mut required = required_of::<ThingCreateRequest>();
    required.sort();
    assert_eq!(required, ["kind", "name", "password"]);
}

#[test]
fn defaults_apply_where_they_are_declared() {
    let bare: ThingCreateRequest =
        serde_json::from_value(json!({ "name": "x", "kind": "k", "password": "p" })).unwrap();
    assert!(!bare.late && bare.tags.is_empty());
    let record = required_of::<Thing>();
    assert!(
        !record.contains(&"late".to_string()),
        "`default` leaves records too"
    );
    assert!(
        record.contains(&"tags".to_string()),
        "`default = \"create\"` leaves records whole"
    );
}

#[test]
fn record_keeps_secrets_out() {
    let record = Thing {
        id: 1,
        owner: 2,
        made_by: 3,
        edited: false,
        name: "x".into(),
        note: None,
        late: false,
        tags: Vec::new(),
        kind: "k".into(),
    };
    let value = serde_json::to_value(record).unwrap();
    assert!(value.get("password").is_none());
    assert_eq!(value["madeBy"], json!(3));
}

#[test]
fn update_event_carries_changed_and_server_mutable_fields_alone() {
    let event = ServerEvent::Thing(ThingEvent::Update {
        id: 1,
        name: None,
        note: Some(None),
        late: None,
        tags: None,
        edited: Some(true),
    });
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        json!({ "serverEvent": "thing", "type": "update", "id": 1, "note": null, "edited": true })
    );
}

#[test]
fn no_commands_makes_events_without_requests() {
    let event = ServerEvent::Watched(server_event::WatchedEvent::Update {
        id: 1,
        count: Some(2),
    });
    assert_eq!(serde_json::to_value(event).unwrap()["count"], json!(2));
    let names: Vec<_> = schemas().into_iter().map(|(name, _)| name).collect();
    assert!(
        !names
            .iter()
            .any(|n| n.starts_with("Watched") && n.ends_with("Request"))
    );
}

#[test]
fn create_included_carries_records_beside_the_record() {
    let event = ServerEvent::Post(server_event::PostEvent::Create(aspen_wire::Created {
        record: Post {
            id: 1,
            things: vec![2],
        },
        included: PostIncluded {
            things: vec!["two".into()],
        },
    }));
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(
        value,
        json!({
            "serverEvent": "post",
            "type": "create",
            "id": 1,
            "things": [2],
            "included": { "things": ["two"] },
        })
    );
    let ServerEvent::Post(server_event::PostEvent::Create(created)) =
        serde_json::from_value(value).unwrap()
    else {
        panic!("not a post's create event");
    };
    assert_eq!(created.id, 1, "the payload derefs to the record");
    assert_eq!(created.included.things, ["two"]);
}

#[test]
fn create_included_is_empty_from_a_deployment_without_it() {
    let event: ServerEvent = serde_json::from_value(json!({
        "serverEvent": "post",
        "type": "create",
        "id": 1,
        "things": [2],
    }))
    .unwrap();
    let ServerEvent::Post(server_event::PostEvent::Create(created)) = event else {
        panic!("not a post's create event");
    };
    assert!(created.included.things.is_empty());
    let schema = serde_json::to_value(schemars::schema_for!(ServerEvent)).unwrap();
    let created = &schema["$defs"]["PostCreated"]["allOf"];
    assert_eq!(
        created[0]["$ref"],
        json!("#/$defs/Post"),
        "the payload's schema is named for its record, which keeps its own"
    );
    assert!(created[1]["properties"]["included"].is_object());
}

#[test]
fn custom_event_is_copied_as_written() {
    let event = ServerEvent::Happened { what: "w".into() };
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        json!({ "serverEvent": "happened", "what": "w" })
    );
}

#[test]
fn no_create_makes_the_update_request_alone() {
    let names: Vec<_> = schemas().into_iter().map(|(name, _)| name).collect();
    assert!(names.contains(&"LentUpdateRequest".to_string()));
    assert!(!names.contains(&"LentCreateRequest".to_string()));
    let request: request::LentUpdateRequest =
        serde_json::from_value(json!({ "until": null })).unwrap();
    assert_eq!(request.until, Some(None));
}

#[test]
fn updatable_is_changed_and_never_set_at_creation() {
    let create = schema_of::<request::SettingCreateRequest>();
    assert!(create["properties"].get("enabled").is_none());
    let update: request::SettingUpdateRequest =
        serde_json::from_value(json!({ "enabled": true })).unwrap();
    assert_eq!(update.enabled, Some(true));
    assert!(required_of::<Setting>().contains(&"enabled".to_string()));
}

#[test]
fn requests_take_fields_they_do_not_know() {
    let unknown = json!({ "name": "x", "token": "t", "colour": "red" });
    assert!(serde_json::from_value::<request::SettingCreateRequest>(unknown.clone()).is_ok());
    assert!(serde_json::from_value::<request::SettingUpdateRequest>(unknown).is_ok());
    for schema in [
        schema_of::<request::SettingCreateRequest>(),
        schema_of::<request::SettingUpdateRequest>(),
    ] {
        assert!(schema.get("additionalProperties").is_none());
    }
}

#[test]
fn no_events_makes_no_event() {
    let schema = serde_json::to_value(schemars::schema_for!(ServerEvent)).unwrap();
    let text = schema.to_string();
    assert!(text.contains("\"thing\""));
    assert!(!text.contains("\"setting\""));
}

#[test]
fn record_attributes_reach_the_record_alone() {
    let lent = Lent {
        id: 1,
        owner: 2,
        until: None,
    };
    assert!(serde_json::to_value(lent).unwrap().get("until").is_none());
    let event = ServerEvent::Lent(server_event::LentEvent::Update {
        id: 1,
        until: Some(None),
    });
    assert_eq!(serde_json::to_value(event).unwrap()["until"], json!(null));
}

#[test]
fn an_updatable_secret_is_replaced_and_never_read_back() {
    let create: request::SettingCreateRequest =
        serde_json::from_value(json!({ "name": "x", "token": "t" })).unwrap();
    assert_eq!(create.token, "t");
    let update: request::SettingUpdateRequest =
        serde_json::from_value(json!({ "token": "u" })).unwrap();
    assert_eq!(update.token.as_deref(), Some("u"));
    let schema = schema_of::<request::SettingUpdateRequest>();
    assert_eq!(schema["properties"]["token"]["type"], json!("string"));
    assert!(schema_of::<Setting>()["properties"].get("token").is_none());
}

#[test]
fn with_names_where_a_default_comes_from() {
    let create: request::SettingCreateRequest =
        serde_json::from_value(json!({ "name": "x", "token": "t" })).unwrap();
    assert!(create.shown);
    let off: request::SettingCreateRequest =
        serde_json::from_value(json!({ "name": "x", "token": "t", "shown": false })).unwrap();
    assert!(!off.shown);
    assert!(!required_of::<request::SettingCreateRequest>().contains(&"shown".to_string()));
    assert!(required_of::<Setting>().contains(&"shown".to_string()));
}

/// A patch of a settings row, which is no entity.
#[message_gen::merge_patch]
#[derive(Debug)]
pub struct Knobs {
    /// Whether it is on.
    pub on: bool,
    pub limit: Option<u32>,
    #[schema(value_type = std::collections::HashMap<String, serde_json::Value>)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn is_merge_patch<T: aspen_wire::MergePatch>() {}

#[test]
fn merge_patch_follows_the_update_requests_rules() {
    let untouched: Knobs = serde_json::from_value(json!({})).unwrap();
    assert!(untouched.on.is_none() && untouched.limit.is_none() && untouched.extra.is_none());
    let cleared: Knobs = serde_json::from_value(json!({ "limit": null, "on": true })).unwrap();
    assert_eq!(cleared.limit, Some(None));
    assert_eq!(cleared.on, Some(true));
    // A field that cannot be cleared reads `null` as absent, and says it takes no `null`.
    let unset: Knobs = serde_json::from_value(json!({ "on": null })).unwrap();
    assert_eq!(unset.on, None);
    let schema = schema_of::<Knobs>();
    assert_eq!(schema["properties"]["on"]["type"], json!("boolean"));
    assert_eq!(
        schema["properties"]["on"]["description"],
        json!("Whether it is on.")
    );
    assert_eq!(
        schema["properties"]["limit"]["type"],
        json!(["integer", "null"])
    );
    assert_eq!(schema["properties"]["extra"]["type"], json!("object"));
    assert!(required_of::<Knobs>().is_empty());
    assert!(schema.get("additionalProperties").is_none());
    assert!(serde_json::from_value::<Knobs>(json!({ "unknown": 1 })).is_ok());

    is_merge_patch::<Knobs>();
    is_merge_patch::<ThingUpdateRequest>();
    let _: Knobs = Knobs::default().clone();
}

fn required_in_event_schema(variant: &str, field: &str) -> bool {
    let schema = serde_json::to_value(schemars::schema_for!(ServerEvent)).unwrap();
    schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["properties"]["serverEvent"]["const"] == json!(variant))
        .and_then(|v| v["required"].as_array())
        .is_some_and(|required| required.contains(&json!(field)))
}

#[test]
fn a_record_requires_the_options_it_always_writes() {
    let record = required_of::<Thing>();
    assert!(
        record.contains(&"note".to_string()),
        "written as `null` or a value"
    );
    let schema = schema_of::<Thing>();
    assert_eq!(
        schema["properties"]["note"]["type"],
        json!(["string", "null"])
    );
    assert!(
        !required_of::<Lent>().contains(&"until".to_string()),
        "`skip_serializing_if` leaves it out"
    );
    assert!(
        !required_of::<ThingUpdateRequest>().contains(&"note".to_string()),
        "a patch leaves out what it does not change"
    );
    let event = serde_json::to_value(schemars::schema_for!(Thing)).unwrap();
    assert!(
        event["required"]
            .as_array()
            .unwrap()
            .contains(&json!("note"))
    );
    assert_eq!(
        event["properties"]["note"],
        json!({"type": ["string", "null"]}),
        "required, still nullable, and with no mark left behind"
    );
}

#[test]
fn a_custom_event_requires_the_options_it_always_writes() {
    assert!(required_in_event_schema("noted", "about"));
    assert!(!required_in_event_schema("noted", "maybe"));
}

/// A response written by hand.
#[message_gen::sent]
#[derive(serde::Serialize, utoipa::ToSchema, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub plain: u32,
    pub nothing_yet: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_out: Option<u32>,
    #[serde(default)]
    pub older: Option<u32>,
    #[schema(required = false)]
    #[schemars(required)]
    pub own_say: Option<u32>,
}

/// An enum written by hand, its variants' fields marked alike.
#[message_gen::sent]
#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Frame {
    Hello { who: Option<String> },
}

#[test]
fn sent_requires_the_options_a_type_always_writes() {
    let mut required = required_of::<Answer>();
    required.sort();
    assert_eq!(required, ["nothingYet", "plain"]);
    assert_eq!(
        schema_of::<Answer>()["properties"]["nothingYet"]["type"],
        json!(["integer", "null"])
    );
    let mut json_required: Vec<String> = serde_json::from_value(
        serde_json::to_value(schemars::schema_for!(Answer)).unwrap()["required"].clone(),
    )
    .unwrap();
    json_required.sort();
    assert_eq!(json_required, ["nothingYet", "ownSay", "plain"]);
    let frame = serde_json::to_value(schemars::schema_for!(Frame)).unwrap();
    assert!(
        frame["oneOf"][0]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("who"))
    );
    assert_eq!(
        frame["oneOf"][0]["properties"]["who"]["type"],
        json!(["string", "null"])
    );
}
