//! Audits the app as VoiceOver on macOS reads it: through the NSAccessibility objects AccessKit's
//! macOS adapter makes of its tree, read in this process (`support/ax.rs`), so no window opens and
//! nothing needs the Accessibility permission:
//! `cargo run -p aspen_gpui --example ax -- http://127.0.0.1:19620 <directory>`.
//! Drives the screens the Linux audit (`a11y`) starts with: the age gate, the deployment's address,
//! signing in, creating an account, a sign-in code, the conversation (where focus must be in the
//! message box once signed in, and the message list a scroll area), a message's menu, a dialog, and
//! each section of Settings (whose list must be a tab group of a tab per section, the one shown
//! chosen, and which must have the headings it has on Linux). Audits each by the rules in
//! `support/ax.rs`, and saves its tree and a picture of it. Exits non-zero, listing them, on any
//! violation. Registers accounts to sign in with, so the deployment must allow registration without
//! an invite. NSAccessibility is macOS's, so elsewhere it only says so.
#![cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        unused_imports,
        reason = "what does not read NSAccessibility serves the macOS build alone"
    )
)]

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

#[cfg(target_os = "macos")]
#[path = "support/ax.rs"]
mod ax;

use aspen_client_core::i18n::tr;
use aspen_client_core::net::MemoryStorage;
use aspen_client_io::{Io, Profile};
use aspen_gpui::settings::Section;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use support::drive::{
    BoxOf, Kept, answer_yes, click_label, hover_newest, linger, open, press, reveal, save,
    section_headings, settle, show_section, shows_box, type_into,
};

/// Why a violation the run finds is left standing: a defect of a crate this client does not
/// fork, each a variant naming it. None is left standing.
#[derive(Debug, Clone, Copy)]
enum Known {}

/// The violations left standing, each by its rule and what it says, on any screen. The run fails
/// when one is found on none, so the fix that removes it removes its entry too.
const KNOWN: &[(&str, &str, Known)] = &[];

/// `violations`, each "screen: rule: where: what", less those [`KNOWN`] leaves standing, with a
/// violation of its own for each entry of it that matched nothing.
fn unexplained(violations: Vec<String>) -> Vec<String> {
    let known = |violation: &str, (rule, what, _): &(&str, &str, Known)| {
        violation.split_once(": ").is_some_and(|(_, found)| {
            found.starts_with(&format!("{rule}: ")) && found.contains(what)
        })
    };
    let mut left: Vec<String> = violations
        .iter()
        .filter(|violation| !KNOWN.iter().any(|entry| known(violation, entry)))
        .cloned()
        .collect();
    for entry in KNOWN {
        let found = violations
            .iter()
            .filter(|violation| known(violation, entry))
            .count();
        if found == 0 {
            left.push(format!(
                "{}: {}: no longer found; remove it from KNOWN ({:?})",
                entry.0, entry.1, entry.2
            ));
        } else {
            println!("left standing ({:?}): {found} violations", entry.2);
        }
    }
    left
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("the ax example reads the app's tree through NSAccessibility, which is macOS's");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    std::fs::create_dir_all(&directory).unwrap();
    let io = Io::new().unwrap();
    let name = support::register(&io, &origin);
    let other = support::register(&io, &origin);
    support::seed_community(&io, &origin, &name, &other);

    let mut cx = support::drive::app();
    let profile = Profile {
        storage: Rc::new(MemoryStorage::default()),
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    let window = open(&mut cx, &io, profile);
    let reader = ax::attach(&mut cx, window);
    let violations = RefCell::new(Vec::new());
    let audit = |cx: &mut HeadlessAppContext, screen: &str, expect: Value| -> Value {
        settle(cx, window, |_| true);
        save(cx, window, &directory, screen);
        audited(
            &reader,
            &directory,
            screen,
            &expect,
            &mut violations.borrow_mut(),
        )
    };

    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::age_gate::question())
            .is_some()
    });
    // An alert dialog over an empty page, as on Linux.
    audit(&mut cx, "age-gate", json!({ "no_main": true }));
    answer_yes(&mut cx, window);
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    audit(&mut cx, "server-form", json!({}));
    type_into(&mut cx, window, &tr::deployment_url_label(), &origin);
    click_label(&mut cx, window, &tr::r#continue());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, "sign-in", json!({}));
    reveal(&mut cx, window, &tr::create_account());
    click_label(&mut cx, window, &tr::create_account());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::confirm_password_label())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, "register", json!({}));
    reveal(&mut cx, window, &tr::sign_in_instead());
    click_label(&mut cx, window, &tr::sign_in_instead());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::create_account()).is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    reveal(&mut cx, window, &tr::device_link::request());
    click_label(&mut cx, window, &tr::device_link::request());
    settle(&mut cx, window, |window| {
        window
            .try_find_by_label(&tr::device_link::code_is_secret())
            .is_some()
    });
    linger(&mut cx, window, Duration::from_millis(500));
    audit(&mut cx, "device-link-code", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    type_into(&mut cx, window, &tr::username_label(), &name);
    type_into(&mut cx, window, &tr::password_label(), support::PASSWORD);
    press(&mut cx, window, "enter");
    settle(&mut cx, window, |window| shows_box(window, "general"));
    linger(&mut cx, window, Duration::from_secs(2));
    audit(
        &mut cx,
        "conversation",
        json!({ "named": [
            { "subrole": "AXLandmarkMain" },
            // A scroll area, which VoiceOver names as focus comes into it.
            { "role": "AXScrollArea", "title": tr::heard::messages() },
        ] }),
    );
    // Signing in puts the keyboard in the open channel's message box.
    let focus = reader.focused();
    let in_box = focus.as_ref().is_some_and(|node| {
        node["role"] == "AXTextArea"
            && node["placeholder"] == BoxOf::Channel("general").placeholder().as_str()
    });
    if !in_box {
        violations.borrow_mut().push(format!(
            "conversation: focus: after signing in focus is on {focus:?}, not the message box"
        ));
    }

    hover_newest(&mut cx, window, "general");
    click_label(&mut cx, window, &tr::more_message_actions());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::delete_message()).is_some()
    });
    audit(&mut cx, "message-menu", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    click_label(&mut cx, window, &tr::invite_people());
    linger(&mut cx, window, Duration::from_secs(1));
    audit(&mut cx, "invite-dialog", json!({}));
    press(&mut cx, window, "escape");
    linger(&mut cx, window, Duration::from_millis(300));

    click_label(&mut cx, window, &tr::settings::title());
    settle(&mut cx, window, |window| {
        window.try_find_by_label(&tr::sign_out()).is_some()
    });
    linger(&mut cx, window, Duration::from_secs(1));
    let found = settings_sections(&mut cx, window, &audit);
    violations.borrow_mut().extend(found);

    let violations = unexplained(violations.into_inner());
    if !violations.is_empty() {
        eprintln!("{} accessibility violations:", violations.len());
        for violation in &violations {
            eprintln!("  {violation}");
        }
        std::process::exit(1);
    }
    println!("no accessibility violations");
}

/// Audits the tree `reader` reads as it stands, keeping its violations under `screen`'s name and
/// the tree in `directory`, and answers the tree.
#[cfg(target_os = "macos")]
fn audited(
    reader: &ax::Reader,
    directory: &Path,
    screen: &str,
    expect: &Value,
    violations: &mut Vec<String>,
) -> Value {
    let tree = reader.dump();
    std::fs::write(
        directory.join(format!("{screen}.json")),
        serde_json::to_string_pretty(&tree).unwrap(),
    )
    .unwrap();
    let found = ax::audit(&tree, expect);
    println!("audited {screen}: {} violations", found.len());
    violations.extend(found.into_iter().map(|found| format!("{screen}: {found}")));
    tree
}

/// Each section of Settings, which is open, shown by its tab and audited, answering where its
/// list is not a tab group named Settings holding a tab per section (a radio button to AppKit),
/// each named by its section, the one shown chosen.
#[cfg(target_os = "macos")]
fn settings_sections(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    audit: &impl Fn(&mut HeadlessAppContext, &str, Value) -> Value,
) -> Vec<String> {
    let mut violations = Vec::new();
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
    let expected: Vec<String> = offered.iter().map(|section| section.name()).collect();
    for shown in &offered {
        show_section(cx, window, *shown);
        let screen = shown.tab_id();
        let tree = audit(cx, &screen, json!({}));
        let lists = of(&tree, &|node| {
            node["role"] == "AXTabGroup" && node["title"] == tr::settings::title().as_str()
        });
        let [list] = lists[..] else {
            violations.push(format!(
                "{screen}: tabs: {} tab groups named Settings, not one",
                lists.len()
            ));
            continue;
        };
        let tabs = of(list, &|node| node["role"] == "AXRadioButton");
        let said: Vec<String> = tabs
            .iter()
            .map(|tab| tab["title"].as_str().unwrap_or_default().to_owned())
            .collect();
        let chosen: Vec<String> = tabs
            .iter()
            .filter(|tab| tab["value"] == json!(1.0))
            .map(|tab| tab["title"].as_str().unwrap_or_default().to_owned())
            .collect();
        if said != expected || chosen != [shown.name()] {
            violations.push(format!(
                "{screen}: tabs: the list says {said:?}, {chosen:?} chosen, not {expected:?}, {:?} \
                 chosen",
                shown.name()
            ));
        }
        // By which VoiceOver's rotor moves from one group of a section to the next.
        let headings: Vec<(String, usize)> = of(&tree, &|node| node["role"] == "AXHeading")
            .into_iter()
            .filter_map(|heading| {
                Some((
                    heading["title"].as_str()?.to_owned(),
                    usize::try_from(heading["level"].as_u64()?).ok()?,
                ))
            })
            .collect();
        for heading in section_headings(*shown) {
            if !headings.contains(&heading) {
                violations.push(format!(
                    "{screen}: headings: no heading {heading:?} among {headings:?}"
                ));
            }
        }
    }
    violations
}

/// Every node of `tree` `wanted` holds of, in the tree's order.
#[cfg(target_os = "macos")]
fn of<'a>(tree: &'a Value, wanted: &dyn Fn(&Value) -> bool) -> Vec<&'a Value> {
    let mut found = Vec::new();
    let mut waiting = vec![tree];
    while let Some(node) = waiting.pop() {
        if wanted(node) {
            found.push(node);
        }
        waiting.extend(node["children"].as_array().into_iter().flatten().rev());
    }
    found
}
