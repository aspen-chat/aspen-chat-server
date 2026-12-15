//! Drives what the client keeps and shows across its protocol headlessly against a running
//! deployment, checking what the deployment and the install hold and saving a PNG of each state:
//! `cargo run -p aspen_gpui --example robust -- http://127.0.0.1:19420 <directory>`.
//!
//! - The deployment's clock offset is kept in the install's storage once the stream is ready.
//! - A message held for a channel's mana is listed above the message box, its tag read as the
//!   person's name rather than written as `<@id>`.
//! - A reaction chip of the reader's own takes the reaction back.
//!
//! Registers two accounts who share a community, so the deployment must allow registration
//! without an invite. A development build only, since the address is plain HTTP at this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::{CreateMessageAnswer, ListReactorsQuery};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{ClockOffsetStore, MemoryStorage, Storage, StorageClockOffsetStore};
use aspen_client_io::{Io, Profile};
use aspen_wire::ChannelId;
use futures::executor::block_on;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use serde_json::json;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use support::drive::{Kept, answer_yes, click_label, linger, open, save, settle, type_into};

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let owner = support::register(&io, &origin);
    let me = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &owner, &me);
    // One session each for every write and read, so the drive does not run into the deployment's
    // sign-in limit.
    let owner_client = support::signed_in(&io, &origin, &owner);
    let my_client = support::signed_in(&io, &origin, &me);

    // A channel whose pool is far smaller than what is posted to it: the first message spends it
    // into debt, and the next waits for it to recharge, a mana a second.
    let community = block_on(owner_client.call(operations::get_channel(&seeded.channel)))
        .expect("reading the seeded channel")
        .community
        .expect("the seeded channel is a community's");
    let slow: ChannelId = block_on(
        owner_client.call(operations::create_channel(
            &serde_json::from_value(json!({
                "community": community, "name": "slow", "sortIndex": 2, "ty": "text",
                "manaMax": 20, "manaRecharge": 1,
            }))
            .unwrap(),
        )),
    )
    .expect("making the slow channel")
    .id;
    let owner_id = block_on(owner_client.call(operations::get_user(&"@me".to_owned())))
        .expect("reading the owner")
        .id;
    let post = |content: String| {
        block_on(my_client.call(operations::create_message(
            &slow,
            &serde_json::from_value(json!({ "content": content })).unwrap(),
        )))
        .expect("posting to the slow channel")
    };
    let first = post("This one spends the whole pool and then some, into debt.".into());
    assert!(
        matches!(first, CreateMessageAnswer::Status201(_)),
        "the first message goes ahead"
    );
    let held = post(format!(
        "Waiting on the pool to fill, <@{}>, which takes a good while at a mana a second.",
        owner_id.0
    ));
    assert!(
        matches!(held, CreateMessageAnswer::Status202(_)),
        "the second message waits for mana"
    );

    let mut cx = support::drive::app();
    let storage: Rc<dyn Storage> = Rc::new(MemoryStorage::default());
    let profile = Profile {
        storage: storage.clone(),
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
    answer_yes(&mut cx, window);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    type_into(&mut cx, window, &tr::deployment_url_label(), &origin);
    click_label(&mut cx, window, &tr::r#continue());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_some()
    });
    type_into(&mut cx, window, &tr::username_label(), &me);
    type_into(&mut cx, window, &tr::password_label(), support::PASSWORD);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::message_placeholder("general"))
            .is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    let url = url::Url::parse(&origin).unwrap();
    assert!(
        StorageClockOffsetStore::new(storage.clone(), &url)
            .load()
            .is_some(),
        "the deployment's clock offset is kept once its stream is ready"
    );

    // The reader alone reacted so, so the chip goes with their reaction.
    click_label(&mut cx, window, &tr::you_reacted_with("🚀"));
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::you_reacted_with("🚀"))
            .is_none()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    let reactors = block_on(my_client.call(operations::list_reactors(
        &seeded.newest,
        &"🚀".to_owned(),
        &ListReactorsQuery::default(),
    )))
    .expect("reading who reacted");
    assert!(reactors.data.is_empty(), "the reaction is taken back");
    save(&mut cx, window, &directory, "reaction-taken-back");

    click_label(&mut cx, window, "slow");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::held::label()).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    save(&mut cx, window, &directory, "held-for-mana");
    let still_held = block_on(my_client.call(operations::list_held_messages(
        &operations::ListHeldMessagesQuery::default(),
    )))
    .expect("reading the held messages");
    assert_eq!(
        still_held.data.len(),
        1,
        "the message still waits while it is shown"
    );
}
