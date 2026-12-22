//! Drives the settings search's jump headlessly against a running deployment, saving a PNG of
//! each state: `cargo run -p aspen_gpui --example settings_search -- <origin> <directory>
//! <operator command…>`, where the operator command runs the deployment's operator subcommands,
//! as `aspen-ul --data <data> --runtime <runtime>` does for Ultra Lite.
//!
//! Registers an administrator, given the deployment's top role by `admin grant`, with the
//! moderation permissions denied it while it runs (`admin grant` leaves them out, but a driver
//! stopped before it put them back may have left them allowed), so the Reports and File transfers
//! tabs are not theirs. The dashboard's search: a query nothing matches says so; a tab they may not
//! open is listed as Access Denied and cannot be picked; a policy below the fold of a tab not open
//! is gone to, its tab opened, scrolled to the middle, its field focused, and outlined; a tab is
//! gone to as its link in the rail, focused and outlined. With motion, the scroll glides there over
//! several frames. A pick whose surface closes before it is drawn is given up: the dashboard opened
//! again outlines nothing. The search, the results, and a jump in the accented pseudo-locale and
//! right to left. Settings: a pick moves the focus into the setting, and Sign-in and security,
//! opened by a pick, asks before it loses a half-typed password. The deployment must allow
//! registration without an invite. A development build only, since the address is plain HTTP at
//! this machine.

#[path = "support/mod.rs"]
#[allow(
    dead_code,
    reason = "what the drivers share serves each driver's part of the app; this one's is not all"
)]
mod support;

use aspen_client_api::UserPreferencesPatch;
use aspen_client_api::operations;
use aspen_client_core::i18n::{ACCENTED, MIRRORED, tr};
use aspen_client_core::preferences::{AccountValue, LANGUAGE, PreferenceStore};
use aspen_client_io::Io;
use futures::executor::block_on;
use gpui_kit::base::LayoutDirection;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::admin::{
    MODERATION, Person, SCREENS, TopRole, WINDOW, open_dashboard, operator, press_role, settle,
    shows,
};
use support::drive::{click, input, linger, press, save, sign_in_at, within};

/// The element whose id is the name `id`, if it is drawn.
fn named(window: &Window, id: &str) -> Option<ElementSnapshot> {
    window.elements().into_iter().find(
        |element| matches!(element.path().last(), Some(ElementId::Name(name)) if name.as_ref() == id),
    )
}

/// The result row that goes to the setting `id`.
fn row(window: &Window, id: &str) -> Option<ElementSnapshot> {
    named(window, &format!("setting-go-{id}"))
}

/// The rail's way to the DMs, which closes the dashboard.
fn dms(window: &Window) -> ElementSnapshot {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .find(|link| {
            link.label()
                .is_some_and(|label| label.starts_with(&tr::dms::label()))
        })
        .expect("the rail's way to the DMs")
}

/// What the search field holds.
fn typed(window: &Window) -> String {
    window
        .find_by_label(&tr::setting_search::label())
        .value()
        .unwrap_or_default()
        .to_owned()
}

/// Empties the search field and types `query` into it, a key at a time.
fn search(cx: &mut HeadlessAppContext, window: AnyWindowHandle, query: &str) {
    shows(cx, window, &tr::setting_search::label());
    cx.update_window(window, |_, window, cx| {
        let field = window.find_by_label(&tr::setting_search::label());
        click(window, &field, cx);
    })
    .unwrap();
    press(cx, window, "secondary-a");
    press(cx, window, "backspace");
    input(cx, window, query);
}

/// Waits for the result row that goes to `id`, then clicks it.
fn pick(cx: &mut HeadlessAppContext, window: AnyWindowHandle, id: &str) {
    settle(cx, window, id, |window| row(window, id).is_some());
    cx.update_window(window, |_, window, cx| {
        let row = row(window, id).unwrap();
        click(window, &row, cx);
    })
    .unwrap();
}

/// The open tab's scroller.
fn content(window: &Window) -> ElementSnapshot {
    named(window, "admin-content").expect("the dashboard's open tab")
}

/// The element labelled `label` inside the element named `container`, of `role` if given.
fn inside(window: &Window, label: &str, container: &str) -> Option<ElementSnapshot> {
    window
        .find_all_by_label(label)
        .into_iter()
        .find(|element| within(element, container))
}

/// Whether `element` holds the keyboard's focus.
fn focused(element: &ElementSnapshot) -> bool {
    element.try_focused().ok().flatten() == Some(true)
}

/// Whether `element`'s middle lies within the open tab's scroller, near enough to its middle to
/// have been scrolled there, unless the tab is scrolled to its end and could go no further.
fn in_the_middle(window: &Window, element: &ElementSnapshot) -> bool {
    let shown = content(window).bounds();
    let at = element.bounds();
    let end = window
        .elements()
        .into_iter()
        .filter(|each| within(each, "admin-content"))
        .map(|each| each.bounds().bottom())
        .fold(px(0.), Pixels::max);
    shown.contains(&at.center())
        && ((at.center().y - shown.center().y).abs() < px(48.) || end <= shown.bottom() + px(32.))
}

/// Runs the app until `done` holds of a rendered frame, moving the executor's clock with real
/// time, which motion is timed by and which otherwise stands still here.
fn with_clock(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window) -> bool,
) {
    let started = Instant::now();
    let mut moved = started;
    loop {
        let now = Instant::now();
        cx.advance_clock(now - moved);
        moved = now;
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
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the screen never showed {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Lets the outline of the last jump go, so the next jump's is its own.
fn outline_gone(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    with_clock(cx, window, "the outline gone", |window| {
        window.try_find("setting-outline").is_none()
    });
}

/// Sets the account's language to `language` and waits for the window to show it.
fn speak(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    language: &str,
    right_to_left: bool,
) {
    let before = tr::setting_search::label();
    block_on(admin.client.call(operations::update_preferences(
        &"@me".to_owned(),
        &UserPreferencesPatch(PreferenceStore::patch(&[AccountValue::new(
            &LANGUAGE,
            &language.to_owned(),
        )])),
    )))
    .expect("writing the language");
    let started = Instant::now();
    while tr::setting_search::label() == before
        || cx.update(|cx| LayoutDirection::global(cx).is_rtl()) != right_to_left
    {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the window never spoke {language}"
        );
        linger(cx, window, Duration::from_millis(50));
    }
    shows(cx, window, &tr::setting_search::label());
}

/// The dashboard's search: nothing found, a tab denied, a policy and a tab gone to, a glide, and
/// a pick given up as the dashboard closes.
fn dashboard(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    open_dashboard(cx, window);

    search(cx, window, "zzqx");
    settle(cx, window, "that nothing matched", |window| {
        !window
            .find_all_by_label(&tr::setting_search::none())
            .is_empty()
    });
    save(cx, window, directory, "dashboard-none");

    // File transfers' tab needs Moderate communities, which the administrator lacks; the policy
    // that lets people send files is on Settings, theirs.
    search(cx, window, "file");
    settle(cx, window, "the transfers tab denied", |window| {
        row(window, "admin.tab.transfers").is_some()
            && row(window, "admin.policies.fileTransfers").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let denied = row(window, "admin.tab.transfers").unwrap();
        assert_eq!(
            denied.disabled(),
            Some(true),
            "the denied tab can be picked"
        );
        let spoken = denied.label().unwrap_or_default();
        assert!(
            spoken.contains(&tr::setting_search::access_denied()),
            "the denied tab says {spoken:?}"
        );
        let allowed = row(window, "admin.policies.fileTransfers").unwrap();
        assert_ne!(
            allowed.disabled(),
            Some(true),
            "the policy cannot be picked"
        );
        click(window, &denied, cx);
    })
    .unwrap();
    linger(cx, window, Duration::from_millis(200));
    cx.update_window(window, |_, window, _| {
        assert_eq!(typed(window), "file", "the denied pick went");
        assert!(row(window, "admin.tab.transfers").is_some());
    })
    .unwrap();
    save(cx, window, directory, "dashboard-denied");

    // A policy far down the Settings tab, from the Overview.
    let evidence = tr::admin::evidence_retention_days();
    search(cx, window, &evidence);
    pick(cx, window, "admin.policies.evidenceRetentionDays");
    settle(
        cx,
        window,
        "the policy scrolled to, focused, and outlined",
        |window| {
            inside(window, &evidence, "admin-content")
                .is_some_and(|field| in_the_middle(window, &field) && focused(&field))
                && window.try_find("setting-outline").is_some()
        },
    );
    cx.update_window(window, |_, window, _| {
        assert!(typed(window).is_empty(), "the field still holds a query");
        let profile = named(window, "deployment-profile-heading").expect("the profile's heading");
        assert!(
            profile.bounds().bottom() < content(window).bounds().top(),
            "the tab was not scrolled"
        );
    })
    .unwrap();
    save(cx, window, directory, "dashboard-policy");
    outline_gone(cx, window);

    // A tab, as its link in the rail.
    search(cx, window, &tr::admin::jobs());
    pick(cx, window, "admin.tab.jobs");
    settle(cx, window, "the Jobs link focused and outlined", |window| {
        named(window, "admin-tab-jobs")
            .is_some_and(|link| focused(&link) && link.selected() == Some(true))
            && window.try_find("setting-outline").is_some()
    });
    save(cx, window, directory, "dashboard-tab");
    outline_gone(cx, window);

    // With motion, the scroll glides: from the top of a short tab, through frames between.
    press_role(cx, window, &tr::admin::overview(), Role::Link);
    settle(cx, window, "the Overview", |window| {
        named(window, "admin-overview-heading").is_some()
    });
    cx.update(|cx| aspen_gpui::motion::hold_still(false, cx));
    search(cx, window, &evidence);
    pick(cx, window, "admin.policies.evidenceRetentionDays");
    let mut heights: Vec<Pixels> = Vec::new();
    let mut mid_glide = false;
    with_clock(cx, window, "the glide's end", |window| {
        let Some(field) = inside(window, &evidence, "admin-content") else {
            return false;
        };
        let y = field.bounds().center().y;
        if heights.last() != Some(&y) {
            heights.push(y);
        }
        heights.len() >= 3 && in_the_middle(window, &field)
    });
    assert!(
        heights.len() >= 3,
        "the scroll jumped rather than glided: {heights:?}"
    );
    // Once more, to see a frame between.
    outline_gone(cx, window);
    press_role(cx, window, &tr::admin::overview(), Role::Link);
    settle(cx, window, "the Overview", |window| {
        named(window, "admin-overview-heading").is_some()
    });
    search(cx, window, &evidence);
    pick(cx, window, "admin.policies.evidenceRetentionDays");
    with_clock(cx, window, "a frame mid-glide", |window| {
        inside(window, &evidence, "admin-content").is_some_and(|field| {
            let shown = content(window).bounds();
            let y = field.bounds().center().y;
            mid_glide = y < shown.bottom() && y > shown.center().y + px(60.);
            mid_glide || in_the_middle(window, &field)
        })
    });
    if mid_glide {
        save(cx, window, directory, "dashboard-gliding");
    }
    outline_gone(cx, window);
    cx.update(|cx| aspen_gpui::motion::hold_still(true, cx));

    // Picked, and the dashboard closed before the pick's setting is drawn: opened again, nothing
    // is outlined, and the focus is not moved into it.
    search(cx, window, &tr::admin::growth());
    settle(cx, window, "growth found", |window| {
        row(window, "admin.growth").is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let (row, dms) = (row(window, "admin.growth").unwrap(), dms(window));
        click(window, &row, cx);
        click(window, &dms, cx);
    })
    .unwrap();
    settle(cx, window, "the dashboard closed", |window| {
        window.find_all_by_label(&tr::admin::tabs()).is_empty()
    });
    open_dashboard(cx, window);
    settle(cx, window, "the Overview's growth", |window| {
        named(window, "admin-growth-heading").is_some()
    });
    linger(cx, window, Duration::from_millis(500));
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find("setting-outline").is_none(),
            "a pick given up outlined its setting"
        );
    })
    .unwrap();
    save(cx, window, directory, "dashboard-given-up");
}

/// The search, its results, and a jump, in the accented pseudo-locale and right to left.
fn languages(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    admin: &Person,
    directory: &Path,
) {
    for (language, right_to_left, name) in [(ACCENTED, false, "accented"), (MIRRORED, true, "rtl")]
    {
        speak(cx, window, admin, language, right_to_left);
        cx.update_window(window, |_, window, _| {
            let field = window.find_by_label(&tr::setting_search::label());
            assert_eq!(
                field.placeholder(),
                Some(tr::setting_search::placeholder().as_str()),
                "the field's placeholder is not in the language shown"
            );
        })
        .unwrap();
        let mana = tr::admin::mana_max();
        search(cx, window, &mana);
        settle(cx, window, "the mana policies found", |window| {
            row(window, "admin.policies.manaMax").is_some()
        });
        save(cx, window, directory, &format!("{name}-results"));
        pick(cx, window, "admin.policies.manaMax");
        settle(cx, window, "the mana policy gone to", |window| {
            inside(window, &mana, "admin-content")
                .is_some_and(|field| in_the_middle(window, &field) && focused(&field))
                && window.try_find("setting-outline").is_some()
        });
        save(cx, window, directory, &format!("{name}-revealed"));
        outline_gone(cx, window);
    }
    speak(cx, window, admin, "en", false);
}

/// Settings: a pick moves the focus into the setting; Sign-in and security, opened by a pick,
/// asks before closing on a half-typed password.
fn settings(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path) {
    // The dashboard's field and Settings' share their label.
    cx.update_window(window, |_, window, cx| {
        let dms = dms(window);
        click(window, &dms, cx);
    })
    .unwrap();
    settle(cx, window, "the dashboard closed", |window| {
        window.find_all_by_label(&tr::admin::tabs()).is_empty()
    });
    press_role(cx, window, &tr::settings::title(), Role::Button);
    settle(cx, window, "Settings", |window| {
        !window.find_all_by_label(&tr::sign_out()).is_empty()
    });
    search(cx, window, &tr::settings::announce_messages());
    pick(cx, window, "user.accessibility.announce");
    settle(cx, window, "the setting focused and outlined", |window| {
        window
            .find_all_by_label(&tr::settings::announce_messages())
            .iter()
            .any(focused)
            && window.try_find("setting-outline").is_some()
    });
    save(cx, window, directory, "settings-focused");
    outline_gone(cx, window);

    search(cx, window, &tr::security::password_heading());
    pick(cx, window, "user.security.password");
    press_role(cx, window, &tr::security::change_password(), Role::Button);
    shows(cx, window, &tr::security::current_password());
    cx.update_window(window, |_, window, cx| {
        let field = window.find_by_label(&tr::security::current_password());
        click(window, &field, cx);
    })
    .unwrap();
    input(cx, window, "half typed");
    press(cx, window, "escape");
    settle(cx, window, "the question before losing it", |window| {
        !window.find_all_by_label(&tr::unsaved::discard()).is_empty()
    });
    save(cx, window, directory, "security-unsaved");
    press_role(cx, window, &tr::unsaved::discard(), Role::Button);
    settle(cx, window, "Sign-in and security closed", |window| {
        window
            .find_all_by_label(&tr::security::current_password())
            .is_empty()
    });
    press(cx, window, "escape");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let origin = args.next().expect("the deployment's origin");
    let directory = PathBuf::from(args.next().expect("the directory to save screens in"));
    let command: Vec<String> = args.collect();
    assert!(!command.is_empty(), "the operator command");
    std::fs::create_dir_all(&directory).unwrap();
    SCREENS.set(directory.clone()).unwrap();
    let io = Io::new().unwrap();
    let admin = Person::new(&io, &origin);
    operator(&command, &["admin", "grant", &admin.name]);
    let _plain = TopRole::denying(&command, &admin.client, &MODERATION);

    let mut cx = support::drive::app();
    let window = sign_in_at(&mut cx, &io, &origin, &admin.name, WINDOW);
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    dashboard(&mut cx, window, &directory);
    languages(&mut cx, window, &admin, &directory);
    settings(&mut cx, window, &directory);
}
