//! Audits the app as a screen reader on Linux reads it: through AT-SPI, from AccessKit's Unix
//! adapter, inside a D-Bus session of its own (`support/atspi.rs`):
//! `cargo run -p aspen_gpui --example a11y -- http://127.0.0.1:19620 <directory> [operator command…]`.
//! Drives each screen and dialog the TypeScript client's axe audit covers that this client has
//! (signing in, creating an account, resetting a password where the deployment sends mail, a
//! sign-in code, the conversation, the title bar Linux's window draws (held out of the tree), a
//! misspelled word and its menu, a message's menu, a dialog, community settings' tabs, each section
//! of Settings (whose list must be tabs that each say their place, the one shown chosen, beside a
//! panel it names) and its search, Sign-in and security, Email where the deployment sends mail, a thread's panel, a channel's pins, message
//! search, a sound's player where this build plays sounds, a person's menu, a voice channel's call
//! and the dialog offering a file in it where this build has WebRTC (failing without it where
//! `ASPEN_WEBRTC_REQUIRED` is set), the activity feed, saved messages, the question a dialog asks
//! before losing what was typed, several accounts (Settings listing them, adding one, and the
//! switcher's menu), and a community's channels and a DM, each alone in a window too narrow for two
//! panes), audits each by the rules in `support/atspi_audit.py`, and by the window's own list of
//! the stops of Tab it has no node for (`unexposed_stops`), and saves its tree and a picture
//! of it. It holds the tree through libatspi's cache too, as Orca does, and checks that what leaves
//! and comes back (the member list, a dialog, a channel) is live there, and that a message focus is
//! on is named by its words, but for a hidden spoiler's. In a channel and in a DM it goes through the
//! whole window by the keyboard, and fails on a control Tab and the arrows never come to. The conversation's tree and the Emoji tab's are checked to be the same in every palette,
//! scheme, and contrast, so the rules hold in each; the colours are held to WCAG's contrast by
//! `theme.rs`'s tests. Exits non-zero, listing them, on any violation.
//! Given the deployment's operator command (`aspen-ul --data <data> --runtime <runtime>` for Ultra
//! Lite), it gives the account the deployment's top role with `admin grant`, allows that role to
//! review reports, manage their categories, and ban users with `admin allow` for as long as it
//! runs (`support::admin::TopRole`), and audits the deployment ban dialog a person's menu opens
//! and the Administration Dashboard's tabs and search too; without it, it says it left them out.
//! Registers accounts to sign in with, so the deployment must allow registration without an
//! invite. Needs `dbus-run-session`, the AT-SPI bus (`at-spi-bus-launcher`), Python's
//! `gi.repository.Atspi`, and Hunspell for a misspelled word and its menu. AT-SPI is Linux's, so
//! elsewhere it only says so.
#![cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        unused_imports,
        reason = "what does not read AT-SPI serves the Linux build alone"
    )
)]

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(target_os = "linux")]
#[path = "support/atspi.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod atspi;

use aspen_client_core::i18n::tr;
use aspen_client_core::net::MemoryStorage;
use aspen_client_io::{Io, Profile};
use aspen_client_webrtc::Audio;
use aspen_gpui::calls::live::CallAudio;
use aspen_gpui::settings::Section;
use aspen_gpui::theme::{Choices, Contrast, ContrastChoice, Look, Palette, SchemeChoice};
use aspen_wire::deployment::DeploymentPermission;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use support::drive::{
    BoxOf, Kept, answer_yes, clear_box, click_channel, click_label, hover_newest, linger,
    listed_channel, open, open_channel, press, reveal, save, section_headings, settle,
    show_section, shows_box, type_into, type_into_box,
};

/// Why a violation the run finds is left standing: a defect of a crate this client does not
/// fork, each a variant naming it. None is left standing.
#[derive(Debug, Clone, Copy)]
enum Known {}

/// The violations left standing, each by the screen it is found on and its rule. The run fails
/// when one is not found, so the fix that removes it removes its entry too.
const KNOWN: &[(&str, &str, Known)] = &[];

/// `violations` less those [`KNOWN`] leaves standing, with a violation of its own for each entry
/// of it that matched nothing.
fn unexplained(violations: Vec<String>) -> Vec<String> {
    let known = |violation: &str, (screen, rule, _): &(&str, &str, Known)| {
        violation.starts_with(&format!("{screen}: {rule}: "))
    };
    let mut left: Vec<String> = violations
        .iter()
        .filter(|violation| !KNOWN.iter().any(|entry| known(violation, entry)))
        .cloned()
        .collect();
    for entry in KNOWN {
        match violations.iter().find(|violation| known(violation, entry)) {
            Some(violation) => println!("left standing ({:?}): {violation}", entry.2),
            None => left.push(format!(
                "{}: {}: no longer found; remove it from KNOWN ({:?})",
                entry.0, entry.1, entry.2
            )),
        }
    }
    left
}

/// Checks what was announced since last asked is `expected`, each politely, keeping a violation
/// under `step` otherwise.
#[cfg(target_os = "linux")]
fn expect_heard(auditor: &mut atspi::Auditor, step: &str, expected: &[String]) {
    let heard = auditor.heard(1.);
    let said: Vec<(&str, &str)> = heard
        .iter()
        .map(|heard| {
            (
                heard["text"].as_str().unwrap_or_default(),
                heard["politeness"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let wanted: Vec<(&str, &str)> = expected
        .iter()
        .map(|text| (text.as_str(), "polite"))
        .collect();
    println!("heard after {step}: {said:?}");
    if said != wanted {
        auditor
            .violations
            .push(format!("{step}: heard {said:?}, not {wanted:?}"));
    }
}

/// Right-clicks the middle of `element`, as a person opening its menu does.
#[cfg(target_os = "linux")]
fn right_click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, element: ElementSnapshot) {
    cx.update_window(window, |_, window, cx| {
        let at = element.bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
}

/// Goes through the whole of `screen` with Tab (within an open modal, which keeps Tab in it),
/// through each list of links and items a stop is in with Down and Up, through each list of tabs
/// with the arrows its axis takes, and with Tab into each of those links and items, whose controls
/// are stops only while focus is in it (`home::rows`), and keeps a violation for each control on it
/// that takes focus and a press and that none of those keys came to: a person without a pointer
/// cannot use it. The handle a row is dragged by is left out, as the keys that move a row are
/// pressed on the row (`rows::drag_handle`).
#[cfg(target_os = "linux")]
fn keys_reach_all(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: &mut atspi::Auditor,
    screen: &str,
) {
    /// More stops than any screen here has, and more rows than any list.
    const MOST: usize = 200;
    let step = |cx: &mut HeadlessAppContext, auditor: &mut atspi::Auditor, key: &str| {
        press(cx, window, key);
        linger(cx, window, Duration::from_millis(60));
        auditor.stops().1
    };
    let mut reached = BTreeSet::new();
    let mut tabbed = BTreeSet::new();
    for _ in 0..MOST {
        let Some(mut at) = step(cx, auditor, "tab") else {
            continue;
        };
        if !tabbed.insert(at.clone()) {
            break;
        }
        // A row's list runs down and stops at its ends; a tab list runs either way its axis does,
        // wrapping, so it is walked until it comes round again.
        let (keys, wraps): (&[&str], bool) = match at.role.as_str() {
            "link" | "list item" => (&["down", "up"], false),
            "page tab" => (&["right", "left", "down", "up"], true),
            _ => (&[], false),
        };
        for key in keys {
            for _ in 0..MOST {
                reached.insert(at.clone());
                if !wraps {
                    into_row(cx, window, auditor, screen, &at, &mut reached);
                }
                match step(cx, auditor, key) {
                    Some(next) if next != at && !(wraps && reached.contains(&next)) => at = next,
                    Some(_) | None => break,
                }
            }
        }
        reached.insert(at);
    }
    let (stops, _) = auditor.stops();
    println!(
        "{screen}: the keys reach {} of {} controls, {} by Tab",
        stops.iter().filter(|stop| reached.contains(stop)).count(),
        stops.len(),
        tabbed.len()
    );
    let handle = tr::drag_channel("");
    for stop in stops {
        if !reached.contains(&stop) && !stop.name.starts_with(&handle) {
            auditor.violations.push(format!(
                "{screen}: tab-stop: {} {:?}: neither Tab nor an arrow comes to it",
                stop.role, stop.name
            ));
        }
    }
}

/// A stop of Tab the tree has no node for, which no reading of the tree shows: Tab comes to it
/// and a screen reader, finding nothing focused, says only the window. The window lists them in
/// its tree's dump (the gpui fork's `A11y::note_unexposed_stop`) in a release build of this
/// driver; a debug build panics on one as it draws it.
#[cfg(target_os = "linux")]
fn unexposed_stops(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: &mut atspi::Auditor,
    screen: &str,
) {
    let dump = cx
        .update_window(window, |_, window, _| window.debug_a11y_tree_json())
        .unwrap()
        .expect("the window's tree, its accessibility being on");
    let dump: Value = serde_json::from_str(&dump).unwrap();
    let stops = dump["unexposed_tab_stops"]
        .as_array()
        .expect("the dump lists the stops with no node");
    for stop in stops {
        auditor.violations.push(format!(
            "{screen}: tab-stop: {}: Tab comes to it and it has no node, for want of a role",
            stop.as_str().unwrap()
        ));
    }
}

/// Goes with Tab from `row`, which focus is on, through the controls in it, keeping each in
/// `reached`, and back to `row` with Shift+Tab.
#[cfg(target_os = "linux")]
fn into_row(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: &mut atspi::Auditor,
    screen: &str,
    row: &atspi::Stop,
    reached: &mut BTreeSet<atspi::Stop>,
) {
    /// More controls than any row has.
    const MOST: usize = 8;
    let step = |cx: &mut HeadlessAppContext, auditor: &mut atspi::Auditor, key: &str| {
        press(cx, window, key);
        linger(cx, window, Duration::from_millis(60));
        auditor.stops().1
    };
    let mut tabs = 0;
    while tabs < MOST {
        let at = step(cx, auditor, "tab");
        tabs += 1;
        if at.as_ref() == Some(row) || !auditor.focus_within(row) {
            break;
        }
        reached.extend(at);
    }
    for _ in 0..tabs {
        if step(cx, auditor, "shift-tab").as_ref() == Some(row) {
            return;
        }
    }
    auditor.violations.push(format!(
        "{screen}: tab-stop: {} {:?}: Shift+Tab from its controls never came back to it",
        row.role, row.name
    ));
}

/// Every node of `tree` whose role is `role`.
#[cfg(target_os = "linux")]
fn of_role<'a>(tree: &'a Value, role: &str) -> Vec<&'a Value> {
    let mut found = Vec::new();
    let mut waiting = vec![tree];
    while let Some(node) = waiting.pop() {
        if node["role"] == role {
            found.push(node);
        }
        waiting.extend(node["children"].as_array().into_iter().flatten().rev());
    }
    found
}

/// Each section of Settings, which is open, shown by its tab and audited. The list says of each
/// section its name, whether it is the one shown, and its place, and nothing more.
#[cfg(target_os = "linux")]
fn settings_sections(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: &mut atspi::Auditor,
    audit: &impl Fn(&mut HeadlessAppContext, &mut atspi::Auditor, &str, Value) -> Value,
) {
    use strum::VariantArray as _;
    let offered: Vec<Section> = cx
        .update_window(window, |_, window, _| {
            Section::VARIANTS
                .iter()
                .copied()
                .filter(|section| window.try_find(section.tab_id()).is_some())
                .collect()
        })
        .unwrap();
    assert!(offered.len() > 1, "Settings lists {offered:?}");
    let place = |at: usize| (at.to_string(), offered.len().to_string());
    for shown in &offered {
        show_section(cx, window, *shown);
        let screen = shown.tab_id();
        let tree = audit(cx, auditor, &screen, json!({}));
        let lists: Vec<&Value> = of_role(&tree, "page tab list")
            .into_iter()
            .filter(|list| list["name"] == tr::settings::title().as_str())
            .collect();
        let [list] = lists[..] else {
            panic!("{screen}: {} lists of sections", lists.len());
        };
        let has = |node: &Value, state: &str| {
            node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|held| held == state))
        };
        let said: Vec<_> = of_role(list, "page tab")
            .into_iter()
            .map(|tab| {
                (
                    tab["name"].as_str().unwrap_or_default().to_owned(),
                    tab["description"].as_str().unwrap_or_default().to_owned(),
                    has(tab, "selected"),
                    has(tab, "focused"),
                    (
                        tab["attributes"]["posinset"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        tab["attributes"]["setsize"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                )
            })
            .collect();
        let expected: Vec<_> = offered
            .iter()
            .enumerate()
            .map(|(at, section)| {
                let here = section == shown;
                (section.name(), String::new(), here, here, place(at + 1))
            })
            .collect();
        if said != expected {
            auditor.violations.push(format!(
                "{screen}: the list says {said:?}, not {expected:?}"
            ));
        }
        // By which a screen reader moves from one group of a section to the next.
        let headings: Vec<(String, usize)> = of_role(&tree, "heading")
            .into_iter()
            .filter_map(|heading| {
                Some((
                    heading["name"].as_str()?.to_owned(),
                    heading["attributes"]["level"].as_str()?.parse().ok()?,
                ))
            })
            .collect();
        for heading in section_headings(*shown) {
            if !headings.contains(&heading) {
                auditor.violations.push(format!(
                    "{screen}: no heading {heading:?} among {headings:?}"
                ));
            }
        }
        // AT-SPI has no role for a tab's panel, which is a scroll pane there, as a browser's is.
        if !of_role(&tree, "scroll pane")
            .iter()
            .any(|panel| panel["name"] == shown.name().as_str())
        {
            auditor
                .violations
                .push(format!("{screen}: no panel is named by its tab"));
        }
    }
}

/// The dashboard's tabs this client draws, each opened from its rail of tabs and audited.
#[cfg(target_os = "linux")]
fn dashboard(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: &mut atspi::Auditor,
    audit: &impl Fn(&mut HeadlessAppContext, &mut atspi::Auditor, &str, Value) -> Value,
) {
    // The tile's name counts the reports awaiting review when there are any, so it is found by
    // its role and place.
    let tile = |window: &Window| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|element| support::drive::within(element, "rail-admin"))
    };
    // The communities on the rail said to be the one shown, as a screen reader hears it.
    let current_communities = |window: &Window| {
        window
            .find_all_by_role(Role::Link)
            .into_iter()
            .filter(|link| {
                support::drive::within(link, "rail-list") && link.selected() == Some(true)
            })
            .count()
    };
    // From a community, which the rail marks as the one shown until the dashboard opens.
    settle(cx, window, |window| {
        tile(window).is_some()
            && window
                .find_all_by_role(Role::Link)
                .iter()
                .any(|link| support::drive::within(link, "rail-list"))
    });
    cx.update_window(window, |_, window, cx| {
        let community = window
            .find_all_by_role(Role::Link)
            .into_iter()
            .find(|link| support::drive::within(link, "rail-list"))
            .unwrap();
        support::drive::click(window, &community, cx);
    })
    .unwrap();
    settle(cx, window, |window| current_communities(window) == 1);
    cx.update_window(window, |_, window, cx| {
        let tile = tile(window).unwrap();
        support::drive::click(window, &tile, cx);
    })
    .unwrap();
    // The dashboard is what the rail says is shown, and no community beside it (`RailPage`).
    settle(cx, window, |window| {
        tile(window).is_some_and(|tile| tile.selected() == Some(true))
            && current_communities(window) == 0
    });
    for (tab, screen, shown) in [
        (
            tr::admin::users(),
            "dashboard-users",
            tr::admin::search_users(),
        ),
        (
            tr::admin::communities(),
            "dashboard-communities",
            tr::admin::search_communities(),
        ),
        (
            tr::admin::moderation_log(),
            "dashboard-moderation-log",
            tr::admin::moderation_log_hint(),
        ),
        (
            tr::reports::title(),
            "dashboard-reports",
            tr::reports::hint(),
        ),
        (
            tr::reports::categories_title(),
            "dashboard-report-categories",
            tr::reports::categories_hint(),
        ),
    ] {
        // The tab in the dashboard's own list: the overview's figures link to some tabs too,
        // under the same names.
        let tab_link = |window: &mut Window| {
            window.find_all_by_label(&tab).into_iter().find(|element| {
                element.role() == Some(Role::Link) && support::drive::within(element, "admin-tabs")
            })
        };
        settle(cx, window, |window| tab_link(window).is_some());
        cx.update_window(window, |_, window, cx| {
            let link = tab_link(window).unwrap();
            support::drive::click(window, &link, cx);
        })
        .unwrap();
        settle(cx, window, |window| {
            !window.find_all_by_label(&shown).is_empty()
        });
        linger(cx, window, Duration::from_secs(1));
        audit(cx, auditor, screen, json!({}));
    }
    // What the dashboard's search finds, a tab (File transfers) and a policy among it, emptied
    // again for what follows.
    let query = "file";
    type_into(cx, window, &tr::setting_search::label(), query);
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::setting_search::label())
            .and_then(|field| field.value().map(str::to_owned))
            .is_some_and(|typed| typed == query)
    });
    linger(cx, window, Duration::from_millis(500));
    audit(cx, auditor, "dashboard-search", json!({}));
    for _ in query.chars() {
        press(cx, window, "backspace");
    }
}

/// Checks the tree of `screen`, `default` as drawn in the default appearance, is the same in every
/// palette, scheme, and contrast, so what the rules found of it holds in each. What a screen shows
/// can change on its own meanwhile (someone's presence going away), so a tree that differs is
/// compared again with the default's drawn afresh, and only a difference that the appearance alone
/// makes is a violation. Leaves the default appearance drawn.
#[cfg(target_os = "linux")]
fn same_in_every_appearance(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    auditor: &mut atspi::Auditor,
    directory: &std::path::Path,
    screen: &str,
    default: Value,
) {
    let mut default = default;
    for palette in Palette::ALL {
        for scheme in [SchemeChoice::Light, SchemeChoice::Dark] {
            for contrast in [ContrastChoice::Standard, ContrastChoice::More] {
                let choices = Choices {
                    palette,
                    scheme,
                    contrast,
                };
                let mut drawn = |cx: &mut HeadlessAppContext, choices: Choices| {
                    cx.update(|cx| {
                        aspen_gpui::theme::apply(choices, WindowAppearance::Light, cx);
                        cx.refresh_windows();
                    });
                    settle(cx, window, |_| true);
                    auditor.dump()
                };
                let appearance = format!(
                    "{screen}-{}-{}-{}",
                    palette.name(),
                    scheme.name(),
                    contrast.name()
                );
                let mut tree = drawn(cx, choices);
                if tree != default {
                    default = drawn(cx, Choices::default());
                    tree = drawn(cx, choices);
                }
                if tree != default {
                    // Kept beside the default's (`{screen}.json`) so the two can be compared.
                    for (name, kept) in [
                        (appearance.clone(), &tree),
                        (format!("{appearance}-default"), &default),
                    ] {
                        std::fs::write(
                            directory.join(format!("{name}.json")),
                            serde_json::to_string_pretty(kept).unwrap(),
                        )
                        .unwrap();
                    }
                    auditor
                        .violations
                        .push(format!("{appearance}: the tree differs from the default's"));
                }
            }
        }
    }
    cx.update(|cx| {
        aspen_gpui::theme::apply(Choices::default(), WindowAppearance::Light, cx);
        cx.refresh_windows();
    });
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the a11y example reads the app's tree through AT-SPI, which is Linux's");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    atspi::own_session();
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let operator: Vec<String> = args.collect();
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let reader = support::signed_in(&io, &origin, &name);
    // The top role `admin grant` makes leaves out what the reports tabs need, and Ban users,
    // which the person menu's Ban from this server needs.
    let allowed = (!operator.is_empty()).then(|| {
        support::admin::operator(&operator, &["admin", "grant", &name]);
        support::admin::TopRole::allowing(
            &operator,
            &reader,
            &[
                DeploymentPermission::ReviewReports,
                DeploymentPermission::ManageReportCategories,
                DeploymentPermission::BanUsers,
            ],
        )
    });
    let other = support::register(&io, &origin);
    let seeded = support::seed_community(&io, &origin, &name, &other);
    // Something pinned and saved, so their lists show a message rather than their empty notes.
    futures::executor::block_on(
        reader.call(aspen_client_api::operations::pin_message(&seeded.newest)),
    )
    .expect("pinning");
    futures::executor::block_on(
        reader.call(aspen_client_api::operations::save_message(&seeded.newest)),
    )
    .expect("saving");
    // An emoji of the community's own, so its Emoji tab lists one.
    support::custom_emoji(
        &reader,
        &io,
        seeded.community,
        "audited",
        support::picture(64, 64, image::ImageFormat::Png, [40, 120, 200]),
    );
    // A thread on it too, with a reply, so its panel shows the thread and its Follow button.
    futures::executor::block_on(
        reader.call(aspen_client_api::operations::open_thread(&seeded.newest)),
    )
    .expect("starting a thread");
    futures::executor::block_on(reader.call(aspen_client_api::operations::reply_in_thread(
        &seeded.newest,
        &support::request(json!({ "content": "The first reply" })),
    )))
    .expect("replying in the thread");
    // A DM with the other, which the narrow window shows alone.
    let me = reader.session().expect("signed in").user_id;
    let pal = support::newest_messages(&reader, seeded.channel, 50)
        .into_iter()
        .map(|message| message.author)
        .find(|author| *author != me)
        .expect("a message by the other");
    let dm = futures::executor::block_on(reader.call(aspen_client_api::operations::open_dm(
        &support::request(json!({ "recipients": [pal] })),
    )))
    .expect("opening a DM")
    .id;

    let mut auditor = atspi::Auditor::start();
    let mut cx = support::drive::app();
    // The call speaks a tone, so the machine's microphone is never opened.
    cx.update(|cx| {
        cx.set_global(CallAudio(Audio::Tone {
            hz: 440.,
            played: std::sync::Arc::new(|_| {}),
            cues: std::sync::Arc::new(|_| {}),
        }));
    });
    let storage = Rc::new(MemoryStorage::default());
    // This machine's Hunspell, with a few words of English.
    let spelling = aspen_gpui::spelling::Setup {
        folders: vec![
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../spelling/tests/fixtures/dictionaries"),
        ],
        enchant: Vec::new(),
        ..aspen_gpui::spelling::Setup::of_the_system(directory.join("learned-words.txt"))
    };
    cx.update(|cx| aspen_gpui::spelling::install(spelling, false, storage.clone(), cx));
    let profile = Profile {
        storage,
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
    atspi::attach(&mut cx, window);
    let audit =
        |cx: &mut HeadlessAppContext, auditor: &mut atspi::Auditor, screen: &str, expect: Value| {
            settle(cx, window, |_| true);
            save(cx, window, &directory, screen);
            unexposed_stops(cx, window, auditor, screen);
            auditor.audit(&directory, screen, expect)
        };

    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::age_gate::question())
            .is_some()
    });
    // The age gate is an alert dialog over an empty page, named by its question, with no
    // heading of level 1, as the TypeScript client's `AgeGate` has none (its `DialogHeading` is
    // of level 3).
    audit(
        &mut cx,
        &mut auditor,
        "age-gate",
        json!({"no_heading_one": true}),
    );
    answer_yes(&mut cx, window);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    audit(&mut cx, &mut auditor, "server-form", json!({}));
    type_into(&mut cx, window, &tr::deployment_url_label(), &origin);
    click_label(&mut cx, window, &tr::r#continue());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, &mut auditor, "sign-in", json!({}));
    reveal(&mut cx, window, &tr::create_account());
    click_label(&mut cx, window, &tr::create_account());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::confirm_password_label())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "register", json!({}));
    reveal(&mut cx, window, &tr::sign_in_instead());
    click_label(&mut cx, window, &tr::sign_in_instead());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::create_account()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    // Offered where the deployment sends mail.
    let resets = cx
        .update_window(window, |_, window, _| {
            window
                .try_find_by_label(&tr::email::forgot_password())
                .is_some()
        })
        .unwrap();
    if resets {
        reveal(&mut cx, window, &tr::email::forgot_password());
        click_label(&mut cx, window, &tr::email::forgot_password());
        settle(&mut cx, window, |window| {
            window.try_find_by_label(&tr::email::reset_back()).is_some()
        });
        audit(&mut cx, &mut auditor, "password-reset", json!({}));
        reveal(&mut cx, window, &tr::email::reset_back());
        click_label(&mut cx, window, &tr::email::reset_back());
        settle(&mut cx, window, |window| {
            window.try_find_by_label(&tr::create_account()).is_some()
        });
    }
    reveal(&mut cx, window, &tr::device_link::request());
    click_label(&mut cx, window, &tr::device_link::request());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::device_link::code_is_secret())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "device-link-code", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));
    type_into(&mut cx, window, &tr::username_label(), &name);
    type_into(&mut cx, window, &tr::password_label(), support::PASSWORD);
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| shows_box(window, "general"));
    linger(&mut cx, window, Duration::from_secs(2));
    let home = audit(
        &mut cx,
        &mut auditor,
        "conversation",
        json!({ "named": [{ "role": "landmark", "kind": "main", "name": "" }] }),
    );

    same_in_every_appearance(
        &mut cx,
        window,
        &mut auditor,
        &directory,
        "conversation",
        home,
    );
    keys_reach_all(&mut cx, window, &mut auditor, "conversation");

    // Contrast: System, the default, follows the desktop portal's contrast as it changes.
    for (high, drawn) in [(true, Contrast::More), (false, Contrast::Standard)] {
        auditor.ask_contrast(high);
        let started = Instant::now();
        loop {
            linger(&mut cx, window, Duration::from_millis(50));
            if cx.update(|cx| cx.global::<Look>().contrast) == drawn {
                break;
            }
            if started.elapsed() > Duration::from_secs(10) {
                auditor.violations.push(format!(
                    "system contrast: the portal asking {} did not draw {drawn:?}",
                    if high { "high" } else { "none" }
                ));
                break;
            }
        }
    }

    // The title bar Linux's window draws where the app decorates it, held out of the tree as
    // the TypeScript client's strip is: its words are the window's title, and its window buttons
    // the window manager's to offer.
    cx.simulate_window_decorations_change(
        window,
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    settle(&mut cx, window, |window| {
        window.try_find(aspen_gpui::title_bar::STRIP_ID).is_some()
    });
    let in_strip: Vec<String> = cx
        .update_window(window, |_, window, _| {
            window
                .elements()
                .into_iter()
                .filter(|element| support::drive::within(element, aspen_gpui::title_bar::STRIP_ID))
                .filter_map(|element| element.label().map(str::to_owned))
                .collect()
        })
        .unwrap();
    if in_strip.is_empty() {
        auditor
            .violations
            .push("title-strip: the strip draws no window buttons to hold out".to_owned());
    }
    audit(
        &mut cx,
        &mut auditor,
        "title-strip",
        json!({ "absent": in_strip }),
    );
    cx.simulate_window_decorations_change(window, Decorations::Server);
    settle(&mut cx, window, |window| {
        window.try_find(aspen_gpui::title_bar::STRIP_ID).is_none()
    });

    // What leaves the screen and comes back is live to a screen reader that held it: a control
    // within one screen, a dialog opened again, and a channel come back to.
    auditor.hold();
    click_label(&mut cx, window, &tr::hide_members());
    linger(&mut cx, window, Duration::from_millis(500));
    click_label(&mut cx, window, &tr::show_members());
    linger(&mut cx, window, Duration::from_millis(500));
    auditor.held("the member list hidden and shown");
    click_label(&mut cx, window, &tr::invite_people());
    linger(&mut cx, window, Duration::from_secs(1));
    auditor.hold();
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(500));
    click_label(&mut cx, window, &tr::invite_people());
    linger(&mut cx, window, Duration::from_secs(1));
    auditor.held("a dialog opened twice");
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(500));
    auditor.hold();
    open_channel(&mut cx, window, seeded.other);
    settle(&mut cx, window, |window| shows_box(window, "random"));
    linger(&mut cx, window, Duration::from_millis(500));
    open_channel(&mut cx, window, seeded.channel);
    settle(&mut cx, window, |window| shows_box(window, "general"));
    linger(&mut cx, window, Duration::from_secs(1));
    auditor.held("a channel left and come back to");

    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::more_message_actions());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::delete_message()).is_some()
    });
    audit(&mut cx, &mut auditor, "message-menu", json!({}));
    press(&mut cx, window, "escape");

    click_label(&mut cx, window, &tr::invite_people());
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, &mut auditor, "invite-dialog", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    click_label(&mut cx, window, &tr::settings::title());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_out()).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    settings_sections(&mut cx, window, &mut auditor, &audit);
    // What the settings search finds, emptied again for the sections that follow.
    let query = "volume";
    type_into(&mut cx, window, &tr::setting_search::label(), query);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::setting_search::label())
            .and_then(|field| field.value().map(str::to_owned))
            .is_some_and(|typed| typed == query)
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "settings-search", json!({}));
    for _ in query.chars() {
        press(&mut cx, window, "backspace");
    }
    show_section(&mut cx, window, Section::Account);
    reveal(&mut cx, window, &tr::security::open());
    click_label(&mut cx, window, &tr::security::open());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::device_link::type_instead())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, &mut auditor, "security", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));
    // Email, which Settings offers where the deployment sends mail.
    let email = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_label(&tr::email::open())
                .iter()
                .any(|element| element.role() == Some(Role::Button))
        })
        .unwrap();
    if email {
        reveal(&mut cx, window, &tr::email::open());
        cx.update_window(window, |_, window, cx| {
            let button = support::drive::find_with_role(window, &tr::email::open(), Role::Button);
            support::drive::click(window, &button, cx);
        })
        .unwrap();
        settle(&mut cx, window, |window| {
            window
                .try_find_by_label(&tr::email::add_address())
                .is_some()
        });
        linger(&mut cx, window, Duration::from_secs(1));
        audit(&mut cx, &mut auditor, "email", json!({}));
        press(&mut cx, window, "escape");
        linger(&mut cx, window, Duration::from_millis(300));
    } else {
        println!("email was not audited: the deployment sends no mail");
    }
    // Manage bots, which Settings offers once developer mode is on.
    show_section(&mut cx, window, Section::Developer);
    reveal(&mut cx, window, &tr::bots::developer_mode());
    cx.update_window(window, |_, window, cx| {
        let mode =
            support::drive::find_with_role(window, &tr::bots::developer_mode(), Role::CheckBox);
        support::drive::click(window, &mode, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window
            .find_all_by_label(&tr::bots::manage())
            .iter()
            .any(|button| button.role() == Some(Role::Button) && button.disabled() != Some(true))
    });
    reveal(&mut cx, window, &tr::bots::manage());
    cx.update_window(window, |_, window, cx| {
        let manage = support::drive::find_with_role(window, &tr::bots::manage(), Role::Button);
        support::drive::click(window, &manage, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::bots::make()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "bots", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    // Arrivals are read out only once the reader asks, and then never their own.
    let quiet = "Posted while arrivals are not read out";
    support::post(&io, &origin, &other, &seeded.channel, quiet);
    linger(&mut cx, window, Duration::from_secs(2));
    expect_heard(&mut auditor, "arrival unasked for", &[]);
    // Past the ten seconds an arrival is read out within, as the web client's
    // (`announce::FRESH_MS`), so turning the setting on does not read it.
    linger(&mut cx, window, Duration::from_secs(10));
    // Pressed as a screen reader presses it.
    show_section(&mut cx, window, Section::Accessibility);
    linger(&mut cx, window, Duration::from_millis(300));
    auditor.press("check box", &tr::settings::announce_messages());
    linger(&mut cx, window, Duration::from_millis(300));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(500));
    let arriving = "Is the release out yet?";
    support::post(&io, &origin, &other, &seeded.channel, arriving);
    support::post(&io, &origin, &name, &seeded.channel, "Posted by the reader");
    linger(&mut cx, window, Duration::from_secs(2));
    // A new account shows its name, as nothing else is set.
    expect_heard(
        &mut auditor,
        "arrival",
        &[tr::notifications::announced(&other, arriving)],
    );

    // A misspelled word in the message box is said to be one, and its menu is named by it, opened
    // by the keyboard.
    type_into_box(&mut cx, window, BoxOf::Channel("general"), "gardne hello ");
    linger(&mut cx, window, Duration::from_secs(1));
    let misspelled = json!({ "misspelled": ["gardne"] });
    audit(&mut cx, &mut auditor, "misspelled", misspelled);
    for key in ["home", "right", "shift-f10"] {
        press(&mut cx, window, key);
    }
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::spelling::learn()).is_some()
    });
    audit(
        &mut cx,
        &mut auditor,
        "misspelled-menu",
        json!({
            "misspelled": ["gardne"],
            "named": [{ "role": "menu", "name": tr::spelling::misspelled("gardne") }],
        }),
    );
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));
    clear_box(&mut cx, window, BoxOf::Channel("general"));

    // A table is a table, its head's cells column headers; a code block too long for the line
    // scrolls, a tab stop then, unnamed as the web client's `pre` is, and its code is read.
    let code = format!(
        "let line = \"{}\";",
        "longer than the window is wide ".repeat(8)
    );
    support::post(
        &io,
        &origin,
        &name,
        &seeded.channel,
        &format!("| Name | Year |\n| --- | --: |\n| Ada | 1843 |\n\n```\n{code}\n```"),
    );
    linger(&mut cx, window, Duration::from_secs(2));
    audit(
        &mut cx,
        &mut auditor,
        "table-and-code",
        json!({ "named": [
            { "role": "table", "name": "" },
            { "role": "column header", "name": "" },
            { "role": "table cell", "name": "" },
            { "role": "panel", "name": "" },
            { "role": "label", "name": "1843" },
            { "role": "static", "name": code },
        ] }),
    );

    // A message focus is on is said by its name alone, so its name is all it says: its author, though
    // its row, under another by them, does not draw them, and its words, but none a spoiler hides.
    let plain = "The ferry leaves at ten past six";
    for content in [plain, "It was the ||gardener||, of course"] {
        support::post(&io, &origin, &name, &seeded.channel, content);
    }
    linger(&mut cx, window, Duration::from_secs(2));
    auditor.reach("article", -1, true);
    for (step, key, holds, hides) in [
        (
            "a focused message with a spoiler",
            "up",
            vec!["It was the", &tr::heard::spoiler(), "of course"],
            Some("gardener"),
        ),
        ("a focused message", "end", vec![plain], None),
    ] {
        linger(&mut cx, window, Duration::from_millis(500));
        let focused = auditor.focused();
        let said = focused
            .as_ref()
            .filter(|node| node["role"] == "article")
            .and_then(|node| node["name"].as_str())
            .unwrap_or_default();
        println!("{step}: {said:?}");
        if !said.starts_with(&name)
            || holds.iter().any(|words| !said.contains(words))
            || hides.is_some_and(|words| said.contains(words))
        {
            auditor.violations.push(format!(
                "{step}: message-words: it is said as {said:?}, which must hold {holds:?} and not \
                 {hides:?}"
            ));
        }
        press(&mut cx, window, key);
    }

    // The thread, opened from its summary under its starter.
    let summary = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Link)
                .into_iter()
                .find(|link| {
                    link.label()
                        .is_some_and(|label| label.starts_with(&tr::threads::replies(1)))
                })
                .expect("the thread's summary")
        })
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        support::drive::click(window, &summary, cx)
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::threads::unfollow()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "thread", json!({}));
    // Closed by the keyboard, it gives focus back to its starter's row, not to nothing.
    for _ in 0..60 {
        press(&mut cx, window, "shift-tab");
        let on_close = cx.update_window(window, |_, window, _| {
            let close = window.find_by_label(&tr::threads::close());
            close.try_focused().ok().flatten() == Some(true)
        });
        if on_close.unwrap() {
            break;
        }
    }
    cx.update_window(window, |_, window, cx| {
        window.key_down("enter", false, cx);
        window.key_up("enter", cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::threads::close()).is_none()
    });
    linger(&mut cx, window, Duration::from_millis(300));
    let focused = auditor.focused();
    let on_starter = focused.as_ref().is_some_and(|node| {
        node["role"] == "article"
            && node["name"]
                .as_str()
                .is_some_and(|name| name.contains(&tr::threads::replies(1)))
    });
    if !on_starter {
        auditor.violations.push(format!(
            "thread-closed: focus: it is on {}, not the message the thread starts at",
            focused.map_or("nothing".to_owned(), |node| format!(
                "{} {}",
                node["role"], node["name"]
            ))
        ));
    }

    click_label(&mut cx, window, &tr::pins::show());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::pins::unpin()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "pins", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    click_label(&mut cx, window, &tr::search::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::search::text()).is_some()
    });
    type_into(&mut cx, window, &tr::search::text(), "release");
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::search::results()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "search", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    // Search's From is a combo box (`MemberPicker`): Up and Down move its active option, which a
    // screen reader's focus follows, and Enter chooses it.
    click_label(&mut cx, window, &tr::search::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::search::text()).is_some()
    });
    let from = tr::search::from();
    let anyone = tr::search::from_anyone();
    click_label(&mut cx, window, &from);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&anyone).is_some()
    });
    audit(&mut cx, &mut auditor, "member-picker", json!({}));
    let mut arrow = |key: &str| {
        press(&mut cx, window, key);
        linger(&mut cx, window, Duration::from_millis(100));
        auditor.stops().1
    };
    let first = arrow("down");
    let second = arrow("down");
    let back = arrow("up");
    let chosen = arrow("enter");
    let options = [&first, &second, &back].map(|at| at.as_ref().map(|at| at.name.as_str()));
    let moved = first.as_ref().is_some_and(|at| at.name == anyone)
        && second.as_ref().is_some_and(|at| at.name != anyone)
        && back == first;
    if !moved {
        auditor.violations.push(format!(
            "member-picker: Down, Down, Up came to {options:?}, not {anyone:?}, a member, {anyone:?}"
        ));
    }
    let closed = cx
        .update_window(window, |_, window, _| {
            window.try_find_by_label(&anyone).is_none()
        })
        .unwrap();
    if !closed || chosen.as_ref().is_none_or(|at| at.name != from) {
        auditor.violations.push(format!(
            "member-picker: Enter on {anyone:?} left focus on {chosen:?}, the list {}",
            if closed { "closed" } else { "open" }
        ));
    }
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    // A sound's player, where the build plays sounds in place; elsewhere it is a file to save.
    if aspen_client_webrtc::AVAILABLE {
        let sound = support::upload(
            &reader,
            &io,
            include_bytes!("../../media/tests/fixtures/tone.opus").to_vec(),
            "tone.opus",
            "audio/ogg",
            json!({ "description": "A steady tone" }),
        );
        futures::executor::block_on(reader.call(aspen_client_api::operations::create_message(
            &seeded.channel,
            &support::request(json!({ "content": "A sound", "attachments": [sound] })),
        )))
        .expect("posting the sound");
        settle(&mut cx, window, |window| {
            window
                .try_find_by_label(&tr::audio::seek("A steady tone"))
                .and_then(|position| position.value().map(str::to_owned))
                .is_some_and(|value| value == tr::audio::position("0:00", "0:02"))
        });
        linger(&mut cx, window, Duration::from_millis(500));
        audit(&mut cx, &mut auditor, "sound-player", json!({}));
    }

    // The channel's menu, and the Channel mana dialog it opens.
    let general = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::Link)
                .into_iter()
                .find(|row| {
                    row.label()
                        .is_some_and(|label| label == "general" || label.starts_with("general, "))
                })
                .expect("the channel list's general")
        })
        .unwrap();
    right_click(&mut cx, window, general);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::channel_actions::mana())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "channel-menu", json!({}));
    click_label(&mut cx, window, &tr::channel_actions::mana());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::channel_actions::mana_recharge())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "channel-mana", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    // A channel's drag handle, pressed as a screen reader presses it, picks the channel up: the
    // arrows alone move it, each move said, until Enter puts it down. Alt with an arrow then moves
    // it back, saying nothing, as nothing is carried.
    expect_heard(&mut auditor, "before carrying", &[]);
    auditor.press("button", &tr::drag_channel("random"));
    linger(&mut cx, window, Duration::from_millis(300));
    press(&mut cx, window, "up");
    linger(&mut cx, window, Duration::from_millis(500));
    press(&mut cx, window, "enter");
    linger(&mut cx, window, Duration::from_millis(500));
    expect_heard(
        &mut auditor,
        "carrying a channel",
        &[
            tr::carrying::picked_up("random"),
            tr::carrying::moved_up("random"),
            tr::carrying::put_down("random"),
        ],
    );
    // Enter put it down without opening it: general, and their messages in it, are still shown.
    cx.update_window(window, |_, window, _| {
        assert!(
            !window
                .find_all_by_label(&tr::profile::show(&other))
                .is_empty(),
            "putting random down opened it"
        );
    })
    .unwrap();
    press(&mut cx, window, "alt-down");
    linger(&mut cx, window, Duration::from_millis(500));
    expect_heard(&mut auditor, "moving a channel put down", &[]);

    // Community settings, each tab of it.
    click_label(&mut cx, window, &tr::community_settings::open());
    for (tab, screen) in [
        (tr::community_settings::overview_tab(), "community-overview"),
        (tr::channel_layout::tab(), "community-layout"),
        (tr::community_settings::roles_tab(), "community-roles"),
        (tr::community_settings::members_tab(), "community-members"),
        (tr::plugins::tab(), "community-plugins"),
        (tr::community_settings::emoji_tab(), "community-emoji"),
    ] {
        settle(&mut cx, window, |window| {
            window
                .find_all_by_label(&tab)
                .iter()
                .any(|found| found.role() == Some(Role::Tab))
        });
        cx.update_window(window, |_, window, cx| {
            let tab = support::drive::find_with_role(window, &tab, Role::Tab);
            support::drive::click(window, &tab, cx);
        })
        .unwrap();
        linger(&mut cx, window, Duration::from_secs(1));
        let tree = audit(&mut cx, &mut auditor, screen, json!({}));
        // The Layout tab's rows, each a stop of Tab only while focus is in it.
        if screen == "community-layout" {
            keys_reach_all(&mut cx, window, &mut auditor, screen);
        }
        // The Emoji tab, whose emoji are pictures with names and controls, in each appearance.
        if screen == "community-emoji" {
            same_in_every_appearance(&mut cx, window, &mut auditor, &directory, screen, tree);
        }
    }
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    // The other member's menu, opened on their name in the conversation.
    settle(&mut cx, window, |window| {
        !window
            .find_all_by_label(&tr::profile::show(&other))
            .is_empty()
    });
    cx.update_window(window, |_, window, cx| {
        let at = window
            .find_all_by_label(&tr::profile::show(&other))
            .last()
            .expect("their name")
            .bounds()
            .center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::user_menu::copy_username())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "person-menu", json!({}));
    if operator.is_empty() {
        press(&mut cx, window, "escape");
        linger(&mut cx, window, Duration::from_millis(300));
    } else {
        // Ban from this server, which Ban users offers, opens the dashboard's ban dialog.
        click_label(&mut cx, window, &tr::deployments::ban());
        settle(&mut cx, window, |window| {
            window.try_find_by_label(&tr::members::ban_now()).is_some()
        });
        linger(&mut cx, window, Duration::from_millis(500));
        audit(&mut cx, &mut auditor, "person-ban-deployment", json!({}));
        press(&mut cx, window, "escape");
        linger(&mut cx, window, Duration::from_millis(300));
    }
    // Their card, which a press on their name shows beside it.
    cx.update_window(window, |_, window, cx| {
        let name = window
            .find_all_by_label(&tr::profile::show(&other))
            .into_iter()
            .last()
            .expect("their name");
        support::drive::click(window, &name, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::profile::card_label(&other))
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "profile-card", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    // The community's voice channel's call, joined, with its files; then the dialog offering a
    // file.
    if support::calls_for("the call's audit") {
        click_channel(&mut cx, window, "lobby");
        settle(&mut cx, window, |window| {
            window.try_find_by_label(&tr::files::offer()).is_some()
        });
        linger(&mut cx, window, Duration::from_secs(1));
        audit(&mut cx, &mut auditor, "call", json!({}));
        click_label(&mut cx, window, &tr::files::offer());
        settle(&mut cx, window, |window| {
            window
                .try_find_by_label(&tr::files::offer_heading())
                .is_some()
        });
        linger(&mut cx, window, Duration::from_millis(500));
        audit(&mut cx, &mut auditor, "call-file-offer", json!({}));
        press(&mut cx, window, "escape");
        click_label(&mut cx, window, &tr::voice::leave());
        settle(&mut cx, window, |window| {
            window
                .try_find_by_label(&tr::voice::call_bar_label())
                .is_none()
        });
    }

    // The DMs, one of them open, whose link is still called by who it is with.
    // Opened by the pointer: a link handed to the app brings its window to the front, and the test
    // platform keeps the window in front past its closing, its tree with it.
    support::drive::open_dms(&mut cx, window);
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&other).is_some()
    });
    click_label(&mut cx, window, &other);
    settle(&mut cx, window, |window| {
        shows_box(window, BoxOf::Dm(&other))
    });
    linger(&mut cx, window, Duration::from_millis(500));
    let tree = audit(
        &mut cx,
        &mut auditor,
        "direct-messages",
        json!({ "named": [{ "role": "link", "name": other }] }),
    );
    let open_dm = of_role(&tree, "link")
        .into_iter()
        .find(|link| link["name"] == other.as_str());
    if open_dm.is_none_or(|link| link["description"] != tr::profile::show(&other).as_str()) {
        auditor.violations.push(format!(
            "direct-messages: description: pressing the DM open is not said to show a profile: \
             {open_dm:?}"
        ));
    }
    keys_reach_all(&mut cx, window, &mut auditor, "direct-messages");

    click_label(&mut cx, window, &tr::activity::open());
    // The Unread tab, read: whatever it holds, or the note that it holds nothing.
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::activity::none_unread())
            .is_some()
            || window
                .try_find_by_label(&tr::activity::mark_all_read())
                .is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, &mut auditor, "activity", json!({}));
    click_label(&mut cx, window, &tr::saved::open());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::saved::remove()).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, &mut auditor, "saved", json!({}));

    // A dialog that saves, asking before it closes on what was typed.
    click_label(&mut cx, window, &tr::profile::edit());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::profile::display_name())
            .is_some()
    });
    type_into(&mut cx, window, &tr::profile::display_name(), "Not saved");
    press(&mut cx, window, "escape");
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::unsaved::discard()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "unsaved-question", json!({}));
    click_label(&mut cx, window, &tr::unsaved::discard());
    linger(&mut cx, window, Duration::from_millis(300));

    // Several accounts: Settings listing them, adding one with the sign-in forms, and the
    // switcher's menu.
    click_label(&mut cx, window, &tr::settings::title());
    show_section(&mut cx, window, Section::Account);
    reveal(&mut cx, window, &tr::accounts::use_several());
    click_label(&mut cx, window, &tr::accounts::use_several());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::accounts::add()).is_some()
    });
    reveal(&mut cx, window, &tr::accounts::add());
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "settings-accounts", json!({}));
    click_label(&mut cx, window, &tr::accounts::add());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "add-account", json!({}));
    type_into(&mut cx, window, &tr::username_label(), &other);
    type_into(&mut cx, window, &tr::password_label(), support::PASSWORD);
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::accounts::acting_as(&other))
            .is_some()
    });
    click_label(&mut cx, window, &tr::accounts::switch());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::accounts::add()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, &mut auditor, "account-switcher", json!({}));
    // Back to the first account, which the dashboard is granted to. It is on its saved messages,
    // where nothing says which account posts; the dashboard's tile, which only it has, shows it is
    // in front.
    cx.update_window(window, |_, window, cx| {
        let unread = tr::accounts::unread(&name);
        let item = window
            .find_all_by_role(Role::MenuItem)
            .into_iter()
            .find(|item| {
                item.label().is_some_and(|label| {
                    label == name || label == unread || label.starts_with(&format!("{name}, "))
                })
            })
            .unwrap_or_else(|| panic!("no account named {name} in the switcher's menu"));
        support::drive::click(window, &item, cx);
    })
    .unwrap();
    settle(&mut cx, window, |window| {
        window.find_all_by_role(Role::MenuItem).is_empty()
    });

    if operator.is_empty() {
        println!("the dashboard was not audited: no operator command was given");
    } else {
        dashboard(&mut cx, window, &mut auditor, &audit);
    }

    // A window too narrow for two panes shows the community's channels alone, which are then
    // its main landmark. The headless platform does not tell a window it was resized, so this
    // one takes the other's place.
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    let narrow = support::drive::sign_in_at(&mut cx, &io, &origin, &name, size(px(600.), px(720.)));
    atspi::attach(&mut cx, narrow);
    settle(&mut cx, narrow, |window| {
        !shows_box(window, "general") && listed_channel(window, "general").is_some()
    });
    linger(&mut cx, narrow, Duration::from_millis(500));
    save(&mut cx, narrow, &directory, "one-pane-index");
    auditor.audit(&directory, "one-pane-index", json!({}));
    // A DM shown alone is the page, its title the page's heading.
    support::drive::open_app_link(&mut cx, narrow, &format!("aspen://app/dms/{}", dm.0));
    settle(&mut cx, narrow, |window| {
        shows_box(window, BoxOf::Dm(&other))
    });
    linger(&mut cx, narrow, Duration::from_millis(500));
    save(&mut cx, narrow, &directory, "one-pane-dm");
    auditor.audit(
        &directory,
        "one-pane-dm",
        json!({ "named": [{ "role": "heading", "name": other, "level": "1" }] }),
    );

    let violations = unexplained(auditor.finish());
    if !violations.is_empty() {
        eprintln!("{} accessibility violations:", violations.len());
        for violation in &violations {
            eprintln!("  {violation}");
        }
        // Exiting skips what is in scope, so the top role is put back first.
        drop(allowed);
        std::process::exit(1);
    }
    println!("no accessibility violations");
}
