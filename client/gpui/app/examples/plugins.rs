//! Drives plugins everywhere the app shows them, headlessly against a running deployment,
//! checking what each change leaves on the deployment and saving a PNG of each state:
//! `cargo build -p aspen-browser && cargo run -p aspen_gpui --example plugins -- <origin>
//! <directory> <operator command…>`, where the operator command runs the deployment's operator
//! subcommands, as `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite. The plugins
//! it installs are the repository's own (`plugins/`), each built for `wasm32-wasip2`.
//!
//! The deployment runs the calendar plugin everywhere and the word filter where a community turns
//! it on, both on; the drive sets that up with the operator command, and takes the forum away.
//! An administrator, given the deployment's top role by `admin grant`, owns a community a member
//! shares. In the dashboard's Plugins tab the administrator turns the word filter off and on,
//! orders the plugins, chooses where it runs, and sets the words it masks everywhere; the forum,
//! installed and then removed by the operator command while the tab is open, comes and goes
//! without a reload. In the community's settings the administrator turns the word filter on,
//! sets the words it flags, brings in the calendar's account and chooses where it announces
//! events, and sees a setting another session changed, and the forum come and go. In the conversation, a message the word filter
//! flags shows its note, whose chip opens to say which plugin wrote it; a message it masked
//! says it changed it; a calendar channel made from Add new is listed with its glyph; and the
//! card the calendar posts for an event counts the administrator going once its button is
//! pressed. The deployment must allow registration without an invite. A development build only,
//! since the address is plain HTTP at this machine. The helper that draws the calendar's own page
//! is `ASPEN_BROWSER`, or the one cargo built beside this example's directory.

#[path = "support/pages.rs"]
#[allow(
    dead_code,
    reason = "this driver shows a deployment's page, not one of its own"
)]
mod pages;
#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::operations;
use aspen_client_api::operations::GetMessageQuery;
use aspen_client_api::{AdminPlugin, CommunityInclude, Mode, PluginInfo};
use aspen_client_core::i18n::tr;
use aspen_client_core::net::{Client, PluginRouteCall};
use aspen_client_core::plugins::plugin_key;
use aspen_client_io::Io;
use aspen_wire::message_enum::Message;
use aspen_wire::plugin::card::CardValue;
use aspen_wire::{ChannelId, CommunityId, MessageId};
use futures::executor::block_on;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use support::drive::{click, linger, save, sign_in_at, within};

const CALENDAR: &str = "com.aspen-chat.calendar";
const WORD_FILTER: &str = "com.aspen-chat.wordfilter";
const FORUM: &str = "com.aspen-chat.forum";

/// Where the screens are saved, and the screen of a wait that times out.
static SCREENS: OnceLock<PathBuf> = OnceLock::new();

/// Wide enough for the dashboard's tab beside its rail of tabs.
const WINDOW: Size<Pixels> = size(px(1440.), px(900.));

/// Runs the app, real time passing, until `done` holds of a rendered frame. A wait that times
/// out saves the screen as `failed.png` and names every label drawn, to show where it stopped.
fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let ready = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                done(window)
            })
            .unwrap();
        if ready {
            return;
        }
        if started.elapsed() > Duration::from_secs(30) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            let labels = cx
                .update_window(window, |_, window, _| {
                    window
                        .find_all_by_role(Role::Button)
                        .into_iter()
                        .chain(window.find_all_by_role(Role::Link))
                        .chain(window.find_all_by_role(Role::Heading))
                        .filter_map(|element| element.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            panic!("the screen never showed {what}; it shows {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until the deployment answers as `holds` says, through `read`, running the app meanwhile
/// so the request a press started is sent. One that times out saves the screen as `failed.png`.
fn until<T>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    read: impl Fn() -> T,
    holds: impl Fn(&T) -> bool,
) -> T {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        let answer = read();
        if holds(&answer) {
            return answer;
        }
        if started.elapsed() > Duration::from_secs(20) {
            save(cx, window, SCREENS.get().unwrap(), "failed");
            panic!("the deployment never held {what}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The element labelled `label` with one of `roles`, inside the element named `container` when
/// one is given.
fn find(
    window: &Window,
    label: &str,
    roles: &[Role],
    container: Option<&str>,
) -> Option<ElementSnapshot> {
    window.find_all_by_label(label).into_iter().find(|element| {
        (roles.is_empty() || element.role().is_some_and(|role| roles.contains(&role)))
            && container.is_none_or(|container| within(element, container))
    })
}

/// Waits until something labelled `label` is drawn.
fn shows(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle(cx, window, label, |window| {
        !window.find_all_by_label(label).is_empty()
    });
}

/// The innermost scroller holding the element, which is scrolled until it shows: a scroll view,
/// or the community settings' tab panel, which scrolls its tab.
fn scroller_of(window: &Window, element: &ElementSnapshot) -> Option<ElementSnapshot> {
    let settings_panel = |view: &ElementSnapshot| {
        view.path().last().is_some_and(
            |id| matches!(id, ElementId::Name(name) if name.as_ref() == "community-settings-panel"),
        )
    };
    window
        .find_all_by_role(Role::ScrollView)
        .into_iter()
        .chain(
            window
                .find_all_by_role(Role::TabPanel)
                .into_iter()
                .filter(settings_panel),
        )
        .filter(|view| element.path().starts_with(view.path()))
        .max_by_key(|view| view.path().len())
}

/// Scrolls the element `target` finds into its scroller's view, or as near it as the scroller
/// goes: one a scroll no longer moves is at its scroller's end.
fn reveal(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    target: impl Fn(&Window) -> Option<ElementSnapshot>,
) {
    let mut was = None;
    for _ in 0..80 {
        let step = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let found = target(window)?;
                let inside = scroller_of(window, &found)?.bounds();
                let at = found.bounds().center();
                if was == Some(at) {
                    return None;
                }
                was = Some(at);
                let step = if at.y > inside.bottom() - px(16.) {
                    -80.
                } else if at.y < inside.top() + px(16.) {
                    80.
                } else {
                    return None;
                };
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: inside.center(),
                        delta: ScrollDelta::Pixels(point(px(0.), px(step))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }),
                    cx,
                );
                Some(())
            })
            .unwrap();
        if step.is_none() {
            return;
        }
        cx.run_until_parked();
    }
    save(cx, window, SCREENS.get().unwrap(), "failed");
    panic!("never scrolled into view");
}

/// Waits until the element labelled `label` with one of `roles` is drawn enabled inside
/// `container`, scrolls to it, then clicks it.
fn press(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    roles: &[Role],
    container: Option<&str>,
) {
    // A control drawn disabled, as one is while its last change is on its way, takes no press.
    let enabled = |window: &Window| {
        find(window, label, roles, container).filter(|element| element.disabled() != Some(true))
    };
    settle(cx, window, label, |window| enabled(window).is_some());
    reveal(cx, window, enabled);
    cx.update_window(window, |_, window, cx| {
        let element = enabled(window).unwrap();
        click(window, &element, cx);
    })
    .unwrap();
}

/// Clicks the field labelled `label` inside `container` and types `text` into it.
fn type_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    container: &str,
    text: &str,
) {
    const FIELDS: [Role; 2] = [Role::TextInput, Role::MultilineTextInput];
    press(cx, window, label, &FIELDS, Some(container));
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
}

/// Scrolls the conversation down until the row of `message` is drawn, as a reader reading down
/// to it would.
fn show_message(cx: &mut HeadlessAppContext, window: AnyWindowHandle, message: MessageId) {
    let row = format!("message-{message}");
    let drawn = |window: &Window| {
        window.elements().into_iter().any(|element| {
            matches!(element.path().last(), Some(ElementId::Name(name)) if name.as_ref() == row)
        })
    };
    for _ in 0..100 {
        cx.run_until_parked();
        let shown = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                drawn(window)
            })
            .unwrap();
        if shown {
            return;
        }
        cx.update_window(window, |_, window, cx| {
            window.scroll(
                SharedString::from("messages"),
                ScrollDelta::Pixels(point(px(0.), px(-400.))),
                cx,
            )
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    save(cx, window, SCREENS.get().unwrap(), "failed");
    panic!("the conversation never drew {message}");
}

/// Clicks the row of the rail or the channel list named `name`, which is said as the name,
/// followed by its marks (", unread", a count of tags) when it has any.
fn press_row(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    let marked = format!("{name}, ");
    let row = |window: &Window| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .find(|row| {
                row.label()
                    .is_some_and(|label| label == name || label.starts_with(&marked))
            })
    };
    settle(cx, window, name, |window| row(window).is_some());
    cx.update_window(window, |_, window, cx| {
        click(window, &row(window).unwrap(), cx)
    })
    .unwrap();
}

/// Runs the deployment's operator subcommand `args`, answering whether it succeeded.
fn operator(command: &[String], args: &[&str]) -> bool {
    Command::new(&command[0])
        .args(&command[1..])
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("running the operator command")
        .success()
}

/// Someone the drive acts as, signed in apart from the window for its own requests.
struct Person {
    name: String,
    client: Client,
}

impl Person {
    fn new(io: &Io, origin: &str) -> Person {
        let name = support::register(io, origin);
        let client = support::signed_in(io, origin, &name);
        Person { name, client }
    }
}

fn admin_plugins(client: &Client) -> Vec<AdminPlugin> {
    block_on(client.call(operations::list_admin_plugins()))
        .expect("reading the installed plugins")
        .data
}

fn installed(client: &Client, id: &str) -> Option<AdminPlugin> {
    admin_plugins(client)
        .into_iter()
        .find(|each| each.plugin.id == id)
}

fn catalogue(client: &Client) -> Vec<PluginInfo> {
    block_on(client.call(operations::list_plugins()))
        .expect("reading the catalogue")
        .data
}

/// The plugin `id` as the catalogue lists it, waiting for the API server to reload after an
/// operator command installed or turned it on.
fn plugin_of(client: &Client, id: &str) -> PluginInfo {
    let started = Instant::now();
    loop {
        if let Some(plugin) = catalogue(client).into_iter().find(|plugin| plugin.id == id) {
            return plugin;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the catalogue never listed {id}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn community_setting(client: &Client, community: CommunityId, plugin: &str, name: &str) -> Value {
    block_on(client.call(operations::list_community_plugins(&community)))
        .expect("reading the community's plugins")
        .data
        .into_iter()
        .find(|used| used.plugin == plugin)
        .map(|used| used.settings[name].clone())
        .unwrap_or(Value::Null)
}

fn message(client: &Client, id: MessageId) -> Message {
    block_on(client.call(operations::get_message(
        &id,
        &GetMessageQuery { include: None },
    )))
    .expect("reading a message")
    .data
}

/// The element ids of a plugin's part of each tab.
fn admin_row(plugin: &str) -> String {
    format!("admin-plugin-{plugin}")
}

fn community_card(plugin: &str) -> String {
    format!("community-plugin-{plugin}")
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    // The repository's example plugins, beside the client it is built from.
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../plugins");
    let command: Vec<String> = args.collect();
    assert!(!command.is_empty(), "the operator command");
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    pages::use_built_helper();
    let io = Io::new().unwrap();

    // The deployment's plugins as the drive needs them.
    let manifest = |name: &str| {
        plugins
            .join(name)
            .join("aspen-plugin.json")
            .display()
            .to_string()
    };
    for (plugin, dir, mode) in [
        (CALENDAR, "calendar", "everywhere"),
        (WORD_FILTER, "word_filter", "optIn"),
    ] {
        if !operator(&command, &["plugins", "show", plugin]) {
            assert!(operator(
                &command,
                &[
                    "plugins",
                    "install",
                    &manifest(dir),
                    "--mode",
                    mode,
                    "--yes"
                ],
            ));
        }
        assert!(operator(&command, &["plugins", "mode", plugin, mode]));
        assert!(operator(&command, &["plugins", "enable", plugin]));
    }
    assert!(operator(
        &command,
        &[
            "plugins",
            "settings",
            WORD_FILTER,
            r#"{"words": null, "action": null}"#
        ],
    ));
    // Left from an earlier drive, if it is there.
    operator(&command, &["plugins", "remove", FORUM, "--yes"]);
    assert!(operator(
        &command,
        &["plugins", "order", CALENDAR, WORD_FILTER]
    ));

    let admin = Person::new(&io, &origin);
    let member = Person::new(&io, &origin);
    assert!(operator(&command, &["admin", "grant", &admin.name]));
    let seeded = support::seed_community(&io, &origin, &admin.name, &member.name);
    let community = block_on(admin.client.call(operations::get_channel(&seeded.channel)))
        .expect("reading general")
        .community
        .expect("general is a community's");

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &admin.name, WINDOW);
    dashboard(
        &mut cx,
        window,
        &admin,
        &command,
        &manifest("forum"),
        &directory,
    );
    community_tab(
        &mut cx,
        window,
        &admin,
        community,
        &command,
        &manifest("forum"),
        &directory,
    );
    conversation(
        &mut cx,
        window,
        &io,
        &origin,
        &admin,
        &member,
        community,
        seeded.channel,
        &directory,
    );
    assert!(operator(
        &command,
        &["plugins", "settings", WORD_FILTER, r#"{"words": null}"#],
    ));
    println!("every plugin check passed");
}

/// The dashboard's Plugins tab: turning the word filter off and on, ordering, choosing where it
/// runs, and its settings; then the forum installed and removed from the terminal while the tab
/// is open.
fn dashboard(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    command: &[String],
    forum: &str,
    directory: &Path,
) {
    let filter = plugin_of(&admin.client, WORD_FILTER);
    let row = admin_row(WORD_FILTER);
    press(cx, window, &tr::admin::open(), &[Role::Link], None);
    press(
        cx,
        window,
        &tr::plugins::admin_tab(),
        &[Role::Link],
        Some("admin-tabs"),
    );
    shows(cx, window, &filter.name);
    shows(cx, window, &tr::plugins::admin_intro());
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "dashboard");

    press(
        cx,
        window,
        &tr::plugins::turn_off(),
        &[Role::Button],
        Some(&row),
    );
    until(
        cx,
        window,
        "the word filter off",
        || installed(&admin.client, WORD_FILTER),
        |plugin| plugin.as_ref().is_some_and(|plugin| !plugin.enabled),
    );
    press(
        cx,
        window,
        &tr::plugins::turn_on(),
        &[Role::Button],
        Some(&row),
    );
    until(
        cx,
        window,
        "the word filter on",
        || installed(&admin.client, WORD_FILTER),
        |plugin| plugin.as_ref().is_some_and(|plugin| plugin.enabled),
    );
    println!("turned the word filter off and on");

    let first = || {
        admin_plugins(&admin.client)
            .first()
            .map(|plugin| plugin.plugin.id.clone())
    };
    press(
        cx,
        window,
        &tr::plugins::move_up(&filter.name),
        &[Role::Button],
        None,
    );
    until(cx, window, "the word filter first", first, |id| {
        id.as_deref() == Some(WORD_FILTER)
    });
    shows(cx, window, &tr::plugins::move_down(&filter.name));
    save(cx, window, directory, "dashboard-ordered");
    press(
        cx,
        window,
        &tr::plugins::move_down(&filter.name),
        &[Role::Button],
        None,
    );
    until(cx, window, "the calendar first", first, |id| {
        id.as_deref() == Some(CALENDAR)
    });
    println!("ordered the plugins");

    let mode = |admin: &Person| installed(&admin.client, WORD_FILTER).map(|p| p.plugin.mode);
    press(
        cx,
        window,
        &tr::plugins::mode(),
        &[Role::Button],
        Some(&row),
    );
    press(cx, window, &tr::plugins::mode_everywhere(), &[], None);
    until(
        cx,
        window,
        "the word filter everywhere",
        || mode(admin),
        |mode| *mode == Some(Mode::Everywhere),
    );
    press(
        cx,
        window,
        &tr::plugins::mode(),
        &[Role::Button],
        Some(&row),
    );
    press(cx, window, &tr::plugins::mode_opt_in(), &[], None);
    until(
        cx,
        window,
        "the word filter opt-in",
        || mode(admin),
        |mode| *mode == Some(Mode::OptIn),
    );
    println!("chose where the word filter runs");

    let words = plugin_key(&filter, "settingWords");
    type_in(cx, window, &words, &row, "zonk");
    press(
        cx,
        window,
        &tr::plugins::save(),
        &[Role::Button],
        Some(&row),
    );
    until(
        cx,
        window,
        "the word filter's words",
        || installed(&admin.client, WORD_FILTER),
        |plugin| {
            plugin
                .as_ref()
                .is_some_and(|plugin| plugin.settings.get("words") == Some(&json!(["zonk"])))
        },
    );
    shows(cx, window, &tr::plugins::saved());
    save(cx, window, directory, "dashboard-saved");
    println!("saved the word filter's words");

    // Installed from the terminal while the tab is open, and turned on, it shows; removed, it
    // goes, with no reload.
    assert!(operator(command, &["plugins", "install", forum, "--yes"]));
    assert!(operator(command, &["plugins", "enable", FORUM]));
    let forum_name = plugin_of(&admin.client, FORUM).name;
    settle(cx, window, "the forum installed", |window| {
        find(
            window,
            &forum_name,
            &[Role::Heading],
            Some("admin-plugins-list"),
        )
        .is_some()
    });
    save(cx, window, directory, "dashboard-installed");
    assert!(operator(command, &["plugins", "remove", FORUM, "--yes"]));
    settle(cx, window, "the forum removed", |window| {
        find(
            window,
            &forum_name,
            &[Role::Heading],
            Some("admin-plugins-list"),
        )
        .is_none()
    });
    println!("the tab followed an install and a removal");
}

/// The community's Plugins tab: turning the word filter on with its account, the words it flags,
/// where the calendar announces events, a setting changed by another session, and the forum come
/// and go.
#[allow(clippy::too_many_arguments)]
fn community_tab(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    community: CommunityId,
    command: &[String],
    forum: &str,
    directory: &Path,
) {
    let filter = plugin_of(&admin.client, WORD_FILTER);
    let calendar = plugin_of(&admin.client, CALENDAR);
    let name = block_on(admin.client.call(operations::get_community(
        &community,
        &operations::GetCommunityQuery { include: None },
    )))
    .expect("reading the community")
    .data
    .name;
    press_row(cx, window, &name);
    press(cx, window, &tr::community_settings::open(), &[], None);
    press(cx, window, &tr::plugins::tab(), &[Role::Tab], None);
    let card = community_card(WORD_FILTER);
    shows(cx, window, &tr::plugins::account_asks());
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "community");

    press(
        cx,
        window,
        &tr::plugins::turn_on(),
        &[Role::Button],
        Some(&card),
    );
    until(
        cx,
        window,
        "the word filter on in the community",
        || {
            block_on(
                admin
                    .client
                    .call(operations::list_community_plugins(&community)),
            )
            .expect("reading the community's plugins")
            .data
        },
        |used| {
            used.iter()
                .any(|used| used.plugin == WORD_FILTER && used.enabled)
        },
    );
    // The card follows: an opt-in plugin that is on here offers to turn it off.
    settle(cx, window, "the word filter's Turn off", |window| {
        find(
            window,
            &tr::plugins::turn_off(),
            &[Role::Button],
            Some(&card),
        )
        .is_some()
    });
    println!("turned the word filter on in the community");

    let watch = plugin_key(&filter, "communityWatchWords");
    type_in(cx, window, &watch, &card, "pizza");
    press(
        cx,
        window,
        &tr::plugins::save(),
        &[Role::Button],
        Some(&card),
    );
    until(
        cx,
        window,
        "the words flagged",
        || community_setting(&admin.client, community, WORD_FILTER, "watchWords"),
        |words| *words == json!(["pizza"]),
    );
    println!("saved the words the word filter flags");

    // The calendar runs everywhere; its account, which posts its cards, is brought in here.
    let calendar_card = community_card(CALENDAR);
    let account = calendar
        .principal
        .expect("the calendar has an account")
        .0
        .to_string();
    press(
        cx,
        window,
        &tr::plugins::bring_account(),
        &[Role::Button],
        Some(&calendar_card),
    );
    until(
        cx,
        window,
        "the calendar's account in the community",
        || {
            block_on(
                admin
                    .client
                    .call(operations::get_community_member(&community, &account)),
            )
            .is_ok()
        },
        |member| *member,
    );
    println!("brought in the calendar's account");

    let announce = plugin_key(&calendar, "announceChannel");
    press(cx, window, &announce, &[Role::Button], Some(&calendar_card));
    press(cx, window, "#general", &[], None);
    press(
        cx,
        window,
        &tr::plugins::save(),
        &[Role::Button],
        Some(&calendar_card),
    );
    until(
        cx,
        window,
        "where the calendar announces",
        || community_setting(&admin.client, community, CALENDAR, "announceChannel"),
        |channel| channel.is_string(),
    );
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "community-set");
    println!("chose where the calendar announces events");

    // Another session changes a setting: the open tab's form follows.
    block_on(admin.client.call(operations::configure_community_plugin(
        &community,
        &WORD_FILTER.to_owned(),
        &json!({ "watchWords": ["pizza", "anchovy"] }),
    )))
    .expect("changing the words flagged elsewhere");
    settle(cx, window, "the words changed elsewhere", |window| {
        find(window, &watch, &[Role::MultilineTextInput], Some(&card))
            .and_then(|field| field.value().map(str::to_owned))
            .is_some_and(|value| value.contains("anchovy"))
    });
    println!("the tab followed a change made elsewhere");

    assert!(operator(command, &["plugins", "install", forum, "--yes"]));
    assert!(operator(command, &["plugins", "enable", FORUM]));
    let forum_name = plugin_of(&admin.client, FORUM).name;
    settle(cx, window, "the forum offered", |window| {
        find(
            window,
            &forum_name,
            &[Role::Heading],
            Some("community-plugins"),
        )
        .is_some()
    });
    save(cx, window, directory, "community-installed");
    assert!(operator(command, &["plugins", "remove", FORUM, "--yes"]));
    settle(cx, window, "the forum gone", |window| {
        find(
            window,
            &forum_name,
            &[Role::Heading],
            Some("community-plugins"),
        )
        .is_none()
    });
    println!("the tab followed an install and a removal");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, "the community's settings closed", |window| {
        find(
            window,
            &filter.name,
            &[Role::Heading],
            Some("community-plugins"),
        )
        .is_none()
    });
}

/// What plugins put in the conversation: a flagged message's note, a masked message's mark, a
/// calendar channel made from Add new, and the card of an event, pressed.
#[allow(clippy::too_many_arguments)]
fn conversation(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    io: &Io,
    origin: &str,
    admin: &Person,
    member: &Person,
    community: CommunityId,
    general: ChannelId,
    directory: &Path,
) {
    let filter = plugin_of(&admin.client, WORD_FILTER);
    let calendar = plugin_of(&admin.client, CALENDAR);
    let flagged = support::post(
        io,
        origin,
        &member.name,
        &general,
        "Who wants pizza tonight?",
    );
    let label = plugin_text_of(&filter, "watchedLabel", &[("word", "pizza")]);
    show_message(cx, window, flagged);
    press(cx, window, &label, &[Role::Button], None);
    settle(cx, window, "the note's popover", |window| {
        find(window, &label, &[Role::Group], None).is_some()
    });
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "note");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    let held = message(&admin.client, flagged);
    assert!(held.altered_by.is_empty(), "{:?}", held.altered_by);
    println!("the flagged message shows its note");

    let masked = support::post(io, origin, &member.name, &general, "Such a zonk idea");
    until(
        cx,
        window,
        "the masked message marked",
        || message(&admin.client, masked),
        |held| held.altered_by.iter().any(|id| id == WORD_FILTER),
    );
    // The mark is written into the message's text, which the screen shows.
    show_message(cx, window, masked);
    linger(cx, window, Duration::from_millis(300));
    save(cx, window, directory, "altered");
    println!("the masked message says the word filter changed it");

    // A calendar channel, made from Add new, among the kinds of channel offered.
    let kind = calendar
        .channel_types
        .first()
        .expect("the calendar adds a kind of channel")
        .clone();
    press(cx, window, &tr::add_new(), &[Role::Button], None);
    let hint = tr::plugins::channel_kind_hint(&calendar.name);
    settle(cx, window, &hint, |window| {
        find(window, &kind.name, &[Role::Button], None)
            .is_some_and(|option| option.description() == Some(hint.as_str()))
    });
    save(cx, window, directory, "add-kinds");
    press(cx, window, &kind.name, &[Role::Button], None);
    // The kind's form, which the choices give way to.
    settle(cx, window, "the new channel's form", |window| {
        find(window, &tr::create(), &[Role::Button], None).is_some()
            && find(window, &kind.name, &[Role::Button], None).is_none()
    });
    cx.update_window(window, |_, window, cx| {
        let field = window.find_by_label(&tr::channel_name_label());
        click(window, &field, cx);
        window.input("events", cx);
    })
    .unwrap();
    press(cx, window, &tr::create(), &[Role::Button], None);
    let made = until(
        cx,
        window,
        "the calendar channel",
        || {
            block_on(admin.client.call(operations::get_community(
                &community,
                &operations::GetCommunityQuery {
                    include: Some(vec![CommunityInclude::Channels]),
                },
            )))
            .expect("reading the community")
            .included
            .channels
            .unwrap_or_default()
        },
        |channels| {
            channels
                .iter()
                .any(|channel| channel.plugin_type.as_deref() == Some(kind.plugin_type.as_str()))
        },
    );
    let events = made
        .iter()
        .find(|channel| channel.plugin_type.as_deref() == Some(kind.plugin_type.as_str()))
        .unwrap()
        .id;
    shows(cx, window, "events");
    linger(cx, window, Duration::from_secs(2));
    save(cx, window, directory, "calendar-channel");
    println!("made a calendar channel from Add new");

    // The calendar announces an event in general, with a card whose button says who is going.
    press_row(cx, window, "general");
    let added = block_on(member.client.plugin_route(
        CALENDAR,
        PluginRouteCall {
            method: "POST".into(),
            path: format!("calendars/{}/events", events.0),
            query: None,
            body: Some(
                json!({ "title": "Launch party", "start": "2030-01-01T18:00:00Z" }).to_string(),
            ),
            content_type: None,
        },
    ))
    .expect("adding an event");
    assert_eq!(added.status, 201, "adding an event: {}", added.body);
    let announced = until(
        cx,
        window,
        "the event announced",
        || {
            support::newest_messages(&admin.client, general, 5)
                .into_iter()
                .find(|held| held.card.is_some())
        },
        Option::is_some,
    )
    .expect("the announcement")
    .id;
    show_message(cx, window, announced);
    shows(cx, window, "Launch party");
    let rsvp = plugin_key(&calendar, "rsvp");
    shows(cx, window, &rsvp);
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "card");
    let going = |client: &Client| -> Option<u64> {
        let window = support::newest_messages(client, general, 5);
        window.iter().rev().find_map(|held| {
            held.card
                .as_ref()?
                .fields
                .iter()
                .find_map(|field| match &field.value {
                    CardValue::Count { count } => Some(*count),
                    _ => None,
                })
        })
    };
    // The member who added the event is going; the administrator's press adds one.
    let before = going(&admin.client).expect("the card's count");
    press(cx, window, &rsvp, &[Role::Button], None);
    until(
        cx,
        window,
        "the administrator going",
        || going(&admin.client),
        |count| *count == Some(before + 1),
    );
    linger(cx, window, Duration::from_millis(500));
    save(cx, window, directory, "card-pressed");
    println!("pressed the card's button");
}

/// `key` of `plugin`'s catalogue with `args` filled, as the app writes it.
fn plugin_text_of(plugin: &PluginInfo, key: &str, args: &[(&str, &str)]) -> String {
    aspen_client_core::plugins::plugin_text(
        plugin,
        &aspen_wire::plugin::PluginText {
            key: key.to_owned(),
            args: args
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        },
    )
}
