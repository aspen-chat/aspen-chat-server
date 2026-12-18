//! Bots and their commands, made over REST as an owner and a bot would, and what the message box
//! offers of them.

use super::drive::within;
use aspen_client_api::{BotAddRequest, BotCreated, CommandList, LoginResponse, operations};
use aspen_client_core::net::{Client, Session};
use aspen_client_io::Io;
use aspen_wire::CommunityId;
use futures::executor::block_on;
use gpui_kit::test::TestQueryExt;
use gpui_kit::*;
use serde_json::json;

/// Makes a bot owned by `owner`, named after `role`, and adds it to `community` with no
/// permissions of its own.
pub fn make_bot(owner: &Client, community: CommunityId, role: &str) -> BotCreated {
    let name = format!("{role}bot{}", fastrand::u32(..));
    let created = block_on(owner.call(operations::create_bot(
        &serde_json::from_value(json!({ "name": name })).unwrap(),
    )))
    .expect("making a bot");
    block_on(owner.call(operations::add_bot(
        &community,
        &created.bot.id,
        &BotAddRequest {
            permissions: Some(Vec::new()),
        },
    )))
    .expect("adding the bot to the community");
    created
}

/// Publishes `commands` as `bot`, signed in with its own token.
pub fn publish(io: &Io, origin: &str, bot: &BotCreated, commands: serde_json::Value) {
    let client = super::client(io, origin);
    let far = chrono::DateTime::parse_from_rfc3339("2100-01-01T00:00:00Z")
        .unwrap()
        .to_utc();
    client.adopt(Session::issued(LoginResponse {
        user_id: bot.bot.id,
        refresh_token: String::new(),
        session_token: bot.token.clone(),
        session_token_expires: far,
        two_factor_enrollment_required: false,
    }));
    let list: CommandList = serde_json::from_value(commands).unwrap();
    block_on(client.call(operations::publish_bot_commands(&bot.bot.id, &list)))
        .expect("publishing the bot's commands");
}

/// What the options the box's list of suggestions offers are read as: each one's label, detail, and
/// description.
pub fn offered(window: &Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListBoxOption)
        .iter()
        .filter(|option| within(option, "command-suggestions"))
        .filter_map(|option| option.label().map(str::to_owned))
        .collect()
}
