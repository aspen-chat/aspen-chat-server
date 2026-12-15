//! Runs the shared vectors in `spec/store/` against the record store, which the TypeScript
//! client's `storeVectors.test.ts` runs against its own: each case is a fresh store, writes made
//! to it, and what its reads answer after each. A step or a read this runner does not know
//! fails its case rather than passing over it.

use aspen_client_api::{
    CategoryMute, ChannelMute, Included, NotificationSetting, ReadState, SavedMessage,
};
use aspen_client_core::notify_rules::{ActivityView, UnreadPlace};
use aspen_client_core::store::{
    CommunityAccess, HeldPlace, Missing, PagedList, RecordStore, Topic,
};
use aspen_wire::deployment::DeploymentPermission;
use aspen_wire::message_enum::server_event::ServerEvent;
use aspen_wire::message_enum::{Channel, Community, Message, UserCommunity};
use aspen_wire::permissions::{Permissions, to_names};
use aspen_wire::user::UserStatusRecord;
use aspen_wire::{CategoryId, ChannelId, CommunityId, MessageId, UserId};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const SPEC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../spec");

#[test]
fn every_store_vector_holds() {
    let templates = read(&Path::new(SPEC).join("store_templates.json"));
    let Value::Object(templates) = templates else {
        panic!("store_templates.json holds an object of templates");
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(Path::new(SPEC).join("store"))
        .expect("spec/store is readable")
        .map(|entry| entry.expect("spec/store lists").path())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "spec/store holds the vector files");
    let mut failures = Vec::new();
    let mut ran = 0;
    for file in files {
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let cases = read(&file)
            .get("cases")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("{name} holds {{\"cases\": [...]}}"));
        for case in cases {
            let title = case
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("(unnamed)");
            let steps = case.get("steps").cloned().unwrap_or(Value::Null);
            ran += 1;
            if let Err(failure) = expand(steps, &templates).and_then(|steps| run(&steps)) {
                failures.push(format!("{name}: {title}: {failure}"));
            }
        }
    }
    assert!(ran > 0, "the vector files hold cases");
    assert!(
        failures.is_empty(),
        "{} of {ran} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn read(path: &Path) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{} is readable: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is JSON: {error}", path.display()))
}

/// Writes out each `{"$name": {...}}` in `value` as the template `name` with the given fields
/// laid over it.
fn expand(value: Value, templates: &Map<String, Value>) -> Result<Value, String> {
    match value {
        Value::Object(object) => {
            if object.len() == 1
                && let Some((key, fields)) = object.iter().next()
                && let Some(name) = key.strip_prefix('$')
            {
                let mut record = templates
                    .get(name)
                    .ok_or_else(|| format!("no template {name}"))?
                    .clone();
                let Value::Object(fields) = expand(fields.clone(), templates)? else {
                    return Err(format!("template {name} is given an object of fields"));
                };
                let Value::Object(record_fields) = &mut record else {
                    return Err(format!("template {name} is an object"));
                };
                record_fields.extend(fields);
                return Ok(record);
            }
            object
                .into_iter()
                .map(|(key, value)| Ok((key, expand(value, templates)?)))
                .collect::<Result<Map<_, _>, String>>()
                .map(Value::Object)
        }
        Value::Array(items) => items
            .into_iter()
            .map(|item| expand(item, templates))
            .collect::<Result<Vec<_>, String>>()
            .map(Value::Array),
        other => Ok(other),
    }
}

type Outcome = Result<(), String>;

fn run(steps: &Value) -> Outcome {
    let steps = steps.as_array().ok_or("steps is a list")?;
    let clock = Rc::new(Cell::new(0_i64));
    let now = clock.clone();
    let mut store = RecordStore::new(Rc::new(move || now.get()));
    let mut touched: Option<HashSet<Topic>> = None;
    for (index, step) in steps.iter().enumerate() {
        let (kind, args) = one_entry(step).map_err(|error| format!("step {index}: {error}"))?;
        let at = |error: String| format!("step {index} ({kind}): {error}");
        match kind {
            "now" => clock.set(parse(args).map_err(at)?),
            "subscribe" => store.subscribe(parse(args).map_err(at)?),
            "unsubscribe" => store.unsubscribe(&parse(args).map_err(at)?),
            "expect" => expect(&store, args).map_err(at)?,
            "expectTouched" => {
                let expected: HashSet<Topic> = parse(args).map_err(at)?;
                let actual = touched
                    .as_ref()
                    .ok_or_else(|| at("no write before it".into()))?;
                if *actual != expected {
                    let mut missing: Vec<&Topic> = expected.difference(actual).collect();
                    let mut extra: Vec<&Topic> = actual.difference(&expected).collect();
                    missing.sort_by_key(|topic| format!("{topic:?}"));
                    extra.sort_by_key(|topic| format!("{topic:?}"));
                    return Err(at(format!("missing {missing:?}, extra {extra:?}")));
                }
            }
            write => {
                store.take_changes();
                apply(&mut store, write, args).map_err(at)?;
                touched = Some(store.take_changes().into_iter().collect());
            }
        }
    }
    Ok(())
}

fn one_entry(step: &Value) -> Result<(&str, &Value), String> {
    let object = step.as_object().ok_or("a step is an object")?;
    let mut entries = object.iter();
    match (entries.next(), entries.next()) {
        (Some((kind, args)), None) => Ok((kind.as_str(), args)),
        _ => Err("a step has one key".into()),
    }
}

fn parse<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("{error} in {value}"))
}

fn field<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
    parse(args.get(name).unwrap_or(&Value::Null)).map_err(|error| format!("{name}: {error}"))
}

fn since(args: &Value) -> Result<Option<i64>, String> {
    field(args, "since")
}

fn apply(store: &mut RecordStore, write: &str, args: &Value) -> Outcome {
    match write {
        "bootstrap" => store.bootstrap(
            field(args, "me")?,
            field::<Vec<Community>>(args, "communities")?,
            field::<Option<Included>>(args, "included")?.unwrap_or_default(),
            field(args, "deployment")?,
        ),
        "event" => store.apply_event(parse::<ServerEvent>(args)?),
        "ingest" => store.ingest(field(args, "included")?, since(args)?),
        "replaceWindow" => store.replace_window(
            field(args, "channel")?,
            field(args, "messages")?,
            field(args, "hasOlder")?,
            field(args, "atLatest")?,
            since(args)?,
        ),
        // The TypeScript client's store has no watched message, so its vectors name none.
        "prependWindow" => store.prepend_window(
            field(args, "channel")?,
            field(args, "messages")?,
            field(args, "hasOlder")?,
            since(args)?,
            None,
        ),
        "appendWindow" => store.append_window(
            field(args, "channel")?,
            field(args, "messages")?,
            field(args, "atLatest")?,
            since(args)?,
        ),
        "addMessage" => store.add_message(field(args, "message")?),
        "setReactions" => store.set_reactions(
            &field::<Vec<MessageId>>(args, "messages")?,
            field(args, "summaries")?,
            since(args)?,
        ),
        "markMissing" => store.mark_missing(parse::<Missing>(args)?),
        "forgetRefusals" => store.forget_refusals(),
        "putReadState" => store.put_read_state(field::<ReadState>(args, "state")?),
        "setLastRead" => store.set_last_read(field(args, "channel")?, field(args, "message")?),
        "markUnread" => store.mark_unread(field::<ReadState>(args, "state")?),
        "releaseUnreadHold" => store.release_unread_hold(field(args, "channel")?),
        "setThreadRead" => store.set_thread_read(field(args, "thread")?, field(args, "message")?),
        "replaceMutes" => store.replace_mutes(
            field::<Vec<ChannelMute>>(args, "mutes")?,
            field::<Vec<CategoryMute>>(args, "categoryMutes")?,
        ),
        "expireMutes" => store.expire_mutes(field(args, "now")?),
        "replaceCollapsed" => {
            store.replace_collapsed(&field::<Vec<CategoryId>>(args, "categories")?)
        }
        "replaceBlocks" => store.replace_blocks(&field::<Vec<UserId>>(args, "users")?),
        "setBlocked" => {
            store.set_blocked(field(args, "user")?, field(args, "blocked")?);
        }
        "setBlockedIdentities" => store.set_blocked_identities(
            &field::<String>(args, "domain")?,
            field::<Option<String>>(args, "home")?.as_deref(),
            field(args, "identities")?,
        ),
        "replaceNotificationSettings" => {
            store
                .replace_notification_settings(field::<Vec<NotificationSetting>>(args, "settings")?)
        }
        "replaceFollows" => store.replace_follows(&field::<Vec<ChannelId>>(args, "threads")?),
        "setDms" => store.set_dms(
            field::<Vec<Channel>>(args, "dms")?,
            field(args, "nextCursor")?,
        ),
        "appendDms" => store.append_dms(
            field::<Vec<Channel>>(args, "dms")?,
            field(args, "nextCursor")?,
        ),
        "setDeploymentPermissions" => store.set_deployment_permissions(&field::<
            Vec<DeploymentPermission>,
        >(
            args, "permissions"
        )?),
        "setOpenReports" => store.set_open_reports(field(args, "open")?),
        "setCommunityOrder" => {
            store.set_community_order(field(args, "community")?, field(args, "sortIndex")?)
        }
        "noteMemberships" => store.note_memberships(
            field::<Vec<UserCommunity>>(args, "memberships")?,
            since(args)?,
        ),
        "forgetUser" => store.forget_user(field(args, "user")?),
        "applyStatuses" => store.apply_statuses(
            &field::<Vec<UserStatusRecord>>(args, "statuses")?,
            since(args)?,
        ),
        "noteStatuses" => store.note_statuses(&field::<Vec<UserStatusRecord>>(args, "statuses")?),
        "setChosenPresence" => store.set_chosen_presence(field(args, "chosen")?),
        "expireChosenPresence" => {
            store.expire_chosen_presence(field(args, "now")?);
        }
        "noteTyping" => store.note_typing(
            field(args, "channel")?,
            field(args, "user")?,
            field(args, "until")?,
        ),
        "expireTyping" => {
            store.expire_typing(field(args, "now")?);
        }
        "forgetTyping" => store.forget_typing(),
        "noteMana" => store.note_mana(field(args, "channel")?, field(args, "mana")?),
        "forgetMana" => store.forget_mana(),
        "setChannelOnline" => store.set_channel_online(
            field(args, "channel")?,
            field(args, "online")?,
            field(args, "since")?,
        ),
        "noteChannelOnline" => store.note_channel_online(
            field(args, "channel")?,
            field(args, "online")?,
            field(args, "at")?,
        ),
        "putIcon" => store.put_icon(field(args, "icon")?),
        "replaceSaves" => store.replace_saves(&field::<Vec<SavedMessage>>(args, "saves")?),
        "setPins" => store.set_pins(field(args, "channel")?, field(args, "pins")?),
        "setFrequentEmoji" => store.set_frequent_emoji(
            field(args, "community")?,
            field(args, "emoji")?,
            field(args, "asOf")?,
        ),
        "addPoll" => store.add_poll(field(args, "poll")?),
        "setMyVote" => store.set_my_vote(
            field(args, "poll")?,
            field(args, "option")?,
            field(args, "voted")?,
        ),
        "setMyWriteIn" => store.set_my_write_in(
            field(args, "poll")?,
            field(args, "option")?,
            field(args, "mine")?,
        ),
        "putHeldMessage" => store.put_held_message(field(args, "message")?),
        "replaceHeldMessages" => store.replace_held_messages(field(args, "messages")?),
        "forgetHeldMessage" => store.forget_held_message(field(args, "id")?),
        "fillScheduledMessage" => store.fill_scheduled_message(field(args, "scheduled")?),
        "replaceScheduledMessages" => store.replace_scheduled_messages(field(args, "scheduled")?),
        "forgetScheduledMessage" => store.forget_scheduled_message(field(args, "id")?),
        "replaceInvites" => store.replace_invites(
            field(args, "community")?,
            field(args, "invites")?,
            field(args, "nextCursor")?,
        ),
        "appendInvites" => store.append_invites(
            field(args, "community")?,
            field(args, "invites")?,
            field(args, "nextCursor")?,
        ),
        "upsertInvite" => store.upsert_invite(field(args, "invite")?),
        "removeInvite" => store.remove_invite(&field::<String>(args, "code")?),
        "replaceBans" => store.replace_bans(
            field(args, "community")?,
            field(args, "bans")?,
            field(args, "nextCursor")?,
        ),
        "appendBans" => store.append_bans(
            field(args, "community")?,
            field(args, "bans")?,
            field(args, "nextCursor")?,
        ),
        "replaceVoiceMutes" => store.replace_voice_mutes(
            field(args, "community")?,
            field(args, "mutes")?,
            field(args, "nextCursor")?,
        ),
        "appendVoiceMutes" => store.append_voice_mutes(
            field(args, "community")?,
            field(args, "mutes")?,
            field(args, "nextCursor")?,
        ),
        "setStandingBan" => store.set_standing_ban(
            field(args, "community")?,
            field(args, "user")?,
            field(args, "ban")?,
        ),
        "setVoiceMuted" => store.set_voice_muted(
            field(args, "community")?,
            field(args, "user")?,
            field(args, "muted")?,
        ),
        "putBulkBan" => store.put_bulk_ban(field(args, "bulkBan")?),
        "setAnnotations" => store.set_annotations(
            &field::<Vec<MessageId>>(args, "messages")?,
            field(args, "annotations")?,
        ),
        "setUserAnnotations" => {
            store.set_user_annotations(field(args, "user")?, field(args, "annotations")?)
        }
        "setPlugins" => store.set_plugins(field(args, "plugins")?),
        "setCommunityPlugins" => {
            store.set_community_plugins(field(args, "community")?, field(args, "plugins")?)
        }
        "putCommunityPlugin" => store.put_community_plugin(field(args, "record")?),
        "setCommands" => store.set_commands(field(args, "channel")?, field(args, "commands")?),
        "clear" => store.clear(),
        unknown => return Err(format!("no step {unknown}")),
    }
    Ok(())
}

fn expect(store: &RecordStore, args: &Value) -> Outcome {
    let name: String = field(args, "query")?;
    let given = args.get("args").cloned().unwrap_or(json!([]));
    let given = given.as_array().ok_or("args is a list")?;
    let answer = query(store, &name, given)?;
    match (args.get("is"), args.get("has")) {
        (Some(is), None) => {
            if answer != *is {
                return Err(format!("{name}{given:?} is {answer}, not {is}"));
            }
        }
        (None, Some(has)) => {
            if let Err(path) = holds(&answer, has, String::new()) {
                return Err(format!(
                    "{name}{given:?} is {answer}, which differs from {has} at {path}"
                ));
            }
        }
        _ => return Err("an expectation says one of is and has".into()),
    }
    Ok(())
}

/// Whether `answer` has what `wanted` gives: of an object, only the keys given, at every depth;
/// of a list, as many items, each as its own.
fn holds(answer: &Value, wanted: &Value, path: String) -> Result<(), String> {
    match (answer, wanted) {
        (Value::Object(answer), Value::Object(wanted)) => {
            for (key, value) in wanted {
                let at = format!("{path}.{key}");
                holds(answer.get(key).unwrap_or(&Value::Null), value, at)?;
            }
            Ok(())
        }
        (Value::Array(answer), Value::Array(wanted)) => {
            if answer.len() != wanted.len() {
                return Err(format!("{path} (length)"));
            }
            for (index, (answer, wanted)) in answer.iter().zip(wanted).enumerate() {
                holds(answer, wanted, format!("{path}[{index}]"))?;
            }
            Ok(())
        }
        (answer, wanted) if answer == wanted => Ok(()),
        _ => Err(if path.is_empty() {
            "the top".into()
        } else {
            path
        }),
    }
}

fn arg<T: DeserializeOwned>(given: &[Value], index: usize) -> Result<T, String> {
    parse(given.get(index).unwrap_or(&Value::Null))
        .map_err(|error| format!("argument {index}: {error}"))
}

fn value<T: serde::Serialize>(answer: T) -> Result<Value, String> {
    serde_json::to_value(answer).map_err(|error| error.to_string())
}

/// A held message's place as the vectors write it, `{"channel": id}` or `{"threadOf": id}`.
fn held_place(place: Option<&Value>) -> Result<HeldPlace, String> {
    let (kind, id) = one_entry(place.ok_or("a held place")?)?;
    match kind {
        "channel" => Ok(HeldPlace::Channel(parse(id)?)),
        "threadOf" => Ok(HeldPlace::ThreadOf(parse(id)?)),
        unknown => Err(format!("no held place {unknown}")),
    }
}

/// A set of permissions as its names, sorted, as both runners write it.
fn permissions(set: Permissions) -> Value {
    let mut names: Vec<String> = to_names(set)
        .into_iter()
        .map(|permission| {
            value(permission)
                .ok()
                .and_then(|name| name.as_str().map(str::to_owned))
                .unwrap_or_default()
        })
        .collect();
    names.sort();
    json!(names)
}

fn access(access: Option<CommunityAccess>) -> Value {
    match access {
        None => Value::Null,
        Some(access) => json!({
            "owner": access.owner,
            "moderator": access.moderator,
            "held": permissions(access.held),
            "roles": access.roles.iter().map(|role| role.id).collect::<Vec<_>>(),
        }),
    }
}

fn place(place: UnreadPlace) -> String {
    match place {
        UnreadPlace::Community(community) => community.0.to_string(),
        UnreadPlace::Dms => "dms".into(),
    }
}

fn query(store: &RecordStore, name: &str, given: &[Value]) -> Result<Value, String> {
    let channel = || arg::<ChannelId>(given, 0);
    let community = || arg::<CommunityId>(given, 0);
    let user = || arg::<UserId>(given, 0);
    let message = || arg::<MessageId>(given, 0);
    match name {
        "myUserId" => value(store.my_user_id()),
        "me" => value(store.me()),
        "user" => value(store.user(user()?)),
        "userNamed" => value(store.user_named(&arg::<String>(given, 0)?)),
        "ownedBots" => value(store.owned_bots()),
        "missing" => {
            value(store.missing(parse(&json!({"kind": given.first(), "id": given.get(1)}))?))
        }
        "community" => value(store.community(community()?)),
        "isMember" => value(store.is_member(community()?)),
        "communities" => value(store.communities()),
        "communityOrder" => value(store.community_order(community()?)),
        "channel" => value(store.channel(channel()?)),
        "channelRemoved" => value(store.channel_removed(channel()?)),
        "channels" => value(store.channels(community()?)),
        "category" => value(store.category(arg(given, 0)?)),
        "categories" => value(store.categories(community()?)),
        "dms" => value(store.dms()),
        "dmActivity" => value(store.dm_activity(channel()?)),
        "dmsComplete" => value(store.dms_complete()),
        "dmsCursor" => value(store.dms_cursor()),
        "people" => value(store.people()),
        "memberIds" => value(store.member_ids(community()?)),
        "members" => value(store.members(community()?)),
        "memberRoles" => value(store.member_roles(community()?, arg(given, 1)?)),
        "nickname" => value(store.nickname(community()?, arg(given, 1)?)),
        "nicknames" => value(
            store
                .nicknames(community()?)
                .into_iter()
                .map(|(user, nickname)| (user.0.to_string(), nickname))
                .collect::<HashMap<_, _>>(),
        ),
        "roles" => value(store.roles(community()?)),
        "customEmoji" => value(store.custom_emoji(community()?)),
        "customEmojiById" => value(store.custom_emoji_by_id(arg(given, 0)?)),
        "channelOverrides" => value(store.channel_overrides(channel()?)),
        "categoryOverrides" => value(store.category_overrides(arg(given, 0)?)),
        "access" => Ok(match given.get(1) {
            Some(user) => access(store.access_of(community()?, parse(user)?)),
            None => access(store.access(community()?)),
        }),
        "channelAccess" => Ok(permissions(store.channel_access(channel()?))),
        "deploymentPermissions" => value(store.deployment_permissions().collect::<Vec<_>>()),
        "moderator" => value(store.moderator()),
        "openReports" => value(store.open_reports()),
        "reportsChanges" => value(store.reports_changes()),
        "emailChanges" => value(store.email_changes()),
        "securityChanges" => value(store.security_changes()),
        "message" => value(store.message(message()?)),
        "messages" => value(store.messages(channel()?)),
        "heldWindows" => value(store.held_windows()),
        "attachment" => value(store.attachment(arg(given, 0)?)),
        "arrivedAt" => value(store.arrived_at(message()?)),
        "departedAt" => value(store.departed_at(message()?)),
        "reactions" => Ok(json!(
            store
                .reactions(message()?)
                .into_iter()
                .flatten()
                .map(|(emoji, summary)| json!({
                    "emoji": emoji,
                    "count": summary.count,
                    "me": summary.me,
                    "users": summary.users,
                }))
                .collect::<Vec<_>>()
        )),
        "readState" => value(store.read_state(channel()?)),
        "unread" => value(store.unread(channel()?)),
        "mentions" => value(store.mentions(channel()?)),
        "placeMentions" => {
            let named: String = arg(given, 0)?;
            let place = if named == "dms" {
                UnreadPlace::Dms
            } else {
                UnreadPlace::Community(parse(&json!(named))?)
            };
            value(store.place_mentions(place))
        }
        "unreadPlaces" => {
            let mut places: Vec<String> = store.unread_places().into_iter().map(place).collect();
            places.sort();
            value(places)
        }
        "unreadChannels" => value(store.unread_channels()),
        "channelsLastMessaged" => value(store.channels_last_messaged(message()?)),
        "unreadTagIn" => value(store.unread_tag_in(message()?)),
        "mentionsMe" => value(store.mentions_me(&arg::<Message>(given, 0)?)),
        "threadRead" => value(store.thread_read(channel()?)),
        "unreadHeld" => value(store.unread_held(channel()?)),
        "follows" => value(store.follows(channel()?)),
        "notificationLevel" => value(store.notification_level(channel()?)),
        "communityDefaultNotificationLevel" => {
            value(store.community_default_notification_level(community()?))
        }
        "communityNotificationLevel" => value(store.community_notification_level(community()?)),
        "categoryNotificationLevel" => {
            value(store.category_notification_level(arg(given, 0)?, arg(given, 1)?))
        }
        "notifies" => value(store.notifies(&arg::<Message>(given, 0)?)),
        "inActivity" => {
            value(store.in_activity(&arg::<Message>(given, 0)?, arg::<ActivityView>(given, 1)?))
        }
        "mute" => value(store.mute(channel()?)),
        "ownMute" => value(store.own_mute(channel()?)),
        "categoryMute" => value(store.category_mute(arg(given, 0)?)),
        "nextMuteEnd" => value(store.next_mute_end()),
        "collapsed" => value(store.collapsed(arg(given, 0)?)),
        "blocked" => value(store.blocked(user()?)),
        "blockedUsers" => value(store.blocked_users()),
        "blockedDmPeer" => value(store.blocked_dm_peer(channel()?)),
        "systemDmPeer" => value(store.system_dm_peer(channel()?)),
        "silenced" => value(store.silenced(user()?)),
        "chosenPresence" => value(store.chosen_presence()),
        "doNotDisturb" => value(store.do_not_disturb()),
        "chosenPresenceEnd" => value(store.chosen_presence_end()),
        "typers" => value(store.typers(channel()?)),
        "mana" => value(store.mana(channel()?)),
        "channelOnline" => value(store.channel_online(channel()?)),
        "linkedMessage" => value(store.linked_message(message()?)),
        "warnedMessage" => value(store.warned_message(message()?)),
        "icon" => value(store.icon(arg(given, 0)?)),
        "saves" => value(store.saves()),
        "isSaved" => value(store.is_saved(message()?)),
        "pins" => value(store.pins(channel()?)),
        "frequentEmoji" => value(store.frequent_emoji(arg(given, 0)?)),
        "reactionChanges" => value(store.reaction_changes()),
        "poll" => value(store.poll(arg(given, 0)?)),
        "myVotes" => value(store.my_votes(arg(given, 0)?)),
        "myWriteIns" => value(store.my_write_ins(arg(given, 0)?)),
        "heldMessages" => value(store.held_messages(held_place(given.first())?)),
        "invites" => value(store.invites(community()?)),
        "invite" => value(store.invite(&arg::<String>(given, 0)?)),
        "bans" => value(store.bans(community()?)),
        "voiceMutes" => value(store.voice_mutes(community()?)),
        "listComplete" => value(store.list_complete(arg::<PagedList>(given, 0)?)),
        "listCursor" => value(store.list_cursor(arg::<PagedList>(given, 0)?)),
        "voiceMuted" => value(store.voice_muted(community()?, arg(given, 1)?)),
        // `null` is the answer that no ban stands; `"unknown"`, that it is not known.
        "standingBan" => match store.standing_ban(community()?, arg(given, 1)?) {
            None => Ok(json!("unknown")),
            Some(ban) => value(ban),
        },
        "bulkBan" => value(store.bulk_ban(arg(given, 0)?)),
        "annotations" => value(store.annotations(message()?)),
        "userAnnotations" => value(store.user_annotations(user()?)),
        "plugins" => value(store.plugins()),
        "plugin" => value(store.plugin(&arg::<String>(given, 0)?)),
        "pluginKind" => Ok(match store.plugin_kind(&arg::<String>(given, 0)?) {
            None => Value::Null,
            Some((plugin, kind)) => json!({"plugin": plugin.id, "kind": value(kind)?}),
        }),
        "communityPlugins" => value(store.community_plugins(community()?)),
        "commands" => value(store.commands(channel()?)),
        "channelVoice" => value(store.channel_voice(channel()?)),
        "myRings" => value(store.my_rings()),
        "shownWhenCollapsed" => value(store.shown_when_collapsed(channel()?)),
        "presenceWatchList" => {
            value(store.presence_watch_list(&arg::<Vec<CommunityId>>(given, 0)?, arg(given, 1)?))
        }
        "presenceCandidates" => value(store.presence_candidates()),
        "heldMessage" => value(store.held_message(arg(given, 0)?)),
        "scheduledMessages" => value(store.scheduled_messages(channel()?)),
        "scheduledMessage" => value(store.scheduled_message(arg(given, 0)?)),
        unknown => Err(format!("no query {unknown}")),
    }
}
