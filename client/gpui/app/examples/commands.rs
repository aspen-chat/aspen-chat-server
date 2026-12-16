//! Drives bots' commands in the message box headlessly against a running deployment, saving
//! each state as a PNG and checking what the deployment holds after each send:
//! `cargo run -p aspen_gpui --example commands -- http://127.0.0.1:18760 <directory>`.
//! The community's owner makes two bots, each publishing its commands with its own token (both
//! answer `kick`), and adds them to the community; the window is a member who types the
//! commands: the picker, a command's form, an argument its pattern refuses, a person picked as
//! an argument, a command two bots answer refused until it names one, and the sends. The
//! deployment must allow registration without an invite. A development build only, since the
//! address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::{BotAddRequest, BotCreated, CommandList, operations};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, Session};
use aspen_client_io::Io;
use aspen_wire::message::MessageKind;
use aspen_wire::message_enum::Message;
use aspen_wire::{CommunityId, UserId};
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;
use std::time::Duration;
use support::drive::{
    Screen, clear, input, linger, press, save, settle, sign_in, type_into, within,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner_name = support::register(&io, &origin);
    let member_name = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner_name, &member_name);
    let owner = support::signed_in(&io, &origin, &owner_name);
    let owner_id = owner.session().expect("signed in").user_id;
    let community = block_on(owner.call(operations::get_channel(&seeded.channel)))
        .expect("reading the channel")
        .community
        .expect("a community's channel");

    let dice = make_bot(&owner, community, "dice");
    publish(
        &io,
        &origin,
        &dice,
        json!({ "commands": [
            {
                "name": "roll",
                "description": "Rolls dice",
                "parameters": [
                    { "name": "dice", "description": "How many, d, and how many sides, as 2d6",
                      "type": "regex", "pattern": "[0-9]+d[0-9]+" },
                    { "name": "note", "description": "What the roll is for", "type": "any",
                      "optional": true },
                ],
            },
            {
                "name": "kick",
                "description": "Removes someone for a while",
                "parameters": [
                    { "name": "who", "description": "Whom to remove", "type": "userId" },
                ],
            },
        ]}),
    );
    let moderator = make_bot(&owner, community, "mod");
    publish(
        &io,
        &origin,
        &moderator,
        json!({ "commands": [
            {
                "name": "kick",
                "description": "Removes someone",
                "parameters": [
                    { "name": "who", "description": "Whom to remove", "type": "userId" },
                ],
            },
        ]}),
    );
    let newest = || {
        support::newest_messages(&owner, seeded.channel, 1)
            .into_iter()
            .next()
            .expect("a message")
    };

    let mut cx = support::drive::app();
    let window = sign_in(&mut cx, &io, &origin, &member_name);
    let general = tr::message_placeholder("general");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&general).is_some()
    });
    let screen = Screen {
        label: general.clone(),
    };

    // "/" offers every bot's commands, the shared name once per bot.
    type_into(&mut cx, window, &general, "/");
    settle(&mut cx, window, |window| options(window).len() == 3);
    linger(&mut cx, window, Duration::from_millis(300));
    save(&mut cx, window, &directory, "commands-picker");

    // Typing narrows them; Enter takes the one chosen, and the form of its arguments shows.
    input(&mut cx, window, "ro");
    settle(&mut cx, window, |window| {
        let offered = options(window);
        offered.len() == 1 && offered[0].starts_with("/roll,")
    });
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::commands::suggestions())
            .is_none()
            && form(window).is_some_and(|form| form.starts_with("/roll <dice> [note]"))
    });
    assert_eq!(screen.value(&mut cx, window), "/roll ");
    save(&mut cx, window, &directory, "commands-form");

    // A value its pattern does not take is marked as it is typed.
    let refused = tr::commands::does_not_fit("dice");
    input(&mut cx, window, "2x6");
    settle(&mut cx, window, |window| {
        form(window).is_some_and(|form| form.contains(&refused))
    });
    save(&mut cx, window, &directory, "commands-does-not-fit");
    for _ in 0..2 {
        press(&mut cx, window, "backspace");
    }
    input(&mut cx, window, "d6");
    settle(&mut cx, window, |window| {
        form(window).is_some_and(|form| !form.contains(&refused))
    });

    // The last parameter takes the rest of the line; sending invokes the command, which the
    // channel shows as the member's message of kind `command`, sent to the bot. The answer
    // installs nothing: the row is drawn once the message's event arrives.
    input(&mut cx, window, " for luck");
    save(&mut cx, window, &directory, "commands-filled");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    let rolled = newest();
    assert_invoked(&rolled, dice.bot.id, r#"/roll 2d6 "for luck""#);
    let row = SharedString::from(format!("message-{}", rolled.id));
    settle(&mut cx, window, |window| {
        window.try_find(row.clone()).is_some()
    });

    // A name two bots answer is offered once for each, with its bot's tag; a person is picked by
    // name and sent as their id.
    input(&mut cx, window, "/ki");
    settle(&mut cx, window, |window| options(window).len() == 2);
    save(&mut cx, window, &directory, "commands-shared-name");
    press(&mut cx, window, "down");
    press(&mut cx, window, "enter");
    let tagged = format!("/kick @{} ", moderator.bot.name);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&general)
            .and_then(|field| field.value().map(|value| value == tagged))
            .unwrap_or(false)
    });
    let start: String = owner_name.chars().take(7).collect();
    input(&mut cx, window, &format!("@{start}"));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::commands::values("who"))
            .is_some()
    });
    save(&mut cx, window, &directory, "commands-person");
    press(&mut cx, window, "enter");
    let picked = format!("{tagged}@{owner_name} ");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&general)
            .and_then(|field| field.value().map(|value| value == picked))
            .unwrap_or(false)
    });
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    let kicked = newest();
    assert_invoked(
        &kicked,
        moderator.bot.id,
        &format!("/kick <@{}>", owner_id.0),
    );

    // Untagged, the shared name is refused in the box, naming both bots; nothing is sent.
    input(&mut cx, window, "/kick someone");
    press(&mut cx, window, "enter");
    let names = [&dice, &moderator].map(|bot| format!("@{}", bot.bot.name));
    settle(&mut cx, window, |window| {
        window
            .find_all_by_role(Role::Alert)
            .iter()
            .filter_map(|alert| alert.label())
            .any(|said| names.iter().all(|name| said.contains(name.as_str())))
    });
    save(&mut cx, window, &directory, "commands-ambiguous");
    linger(&mut cx, window, Duration::from_millis(500));
    assert_eq!(newest().id, kicked.id, "nothing was sent");
    clear(&mut cx, window, &general);

    // A line naming no command here is a message.
    input(&mut cx, window, "/shrug");
    press(&mut cx, window, "enter");
    screen.wait_empty(&mut cx, window);
    let plain = newest();
    assert_eq!(plain.kind, MessageKind::Standard);
    assert_eq!(plain.content, "/shrug");
    println!("commands: every check passed");
}

/// Makes a bot owned by `owner`, named after `role`, and adds it to `community` with no
/// permissions of its own.
fn make_bot(owner: &Client, community: CommunityId, role: &str) -> BotCreated {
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
fn publish(io: &Io, origin: &str, bot: &BotCreated, commands: serde_json::Value) {
    let client = support::client(io, origin);
    let far = chrono::DateTime::parse_from_rfc3339("2100-01-01T00:00:00Z")
        .unwrap()
        .to_utc();
    client.adopt(Session::issued(
        bot.bot.id,
        String::new(),
        bot.token.clone(),
        far,
        false,
    ));
    let list: CommandList = serde_json::from_value(commands).unwrap();
    block_on(client.call(operations::publish_bot_commands(&bot.bot.id, &list)))
        .expect("publishing the bot's commands");
}

/// What the options the box's list offers are read as: each one's label, detail, and
/// description.
fn options(window: &mut Window) -> Vec<String> {
    window
        .find_all_by_role(Role::ListBoxOption)
        .iter()
        .filter(|option| within(option, "command-suggestions"))
        .filter_map(|option| option.label().map(str::to_owned))
        .collect()
}

/// The command's form above the box, as it is read, while it shows.
fn form(window: &mut Window) -> Option<String> {
    window
        .find_all_by_role(Role::Group)
        .iter()
        .filter_map(|group| group.label())
        .find(|label| label.starts_with('/'))
        .map(str::to_owned)
}

/// That `message` shows a command sent to `bot`, written as `text`.
fn assert_invoked(message: &Message, bot: UserId, text: &str) {
    assert_eq!(message.kind, MessageKind::Command, "{message:?}");
    assert_eq!(message.command_bot, Some(bot));
    assert_eq!(message.content, text);
}
