//! Driving the app in a headless window: GPUI's offscreen renderer draws it, controls are found
//! by their accessible labels, and the pointer and keys are sent as the platform would.

use aspen_client_core::i18n::tr;
use aspen_client_core::net::{MemoryStorage, Storage, VaultBackend, VaultRead};
use aspen_client_core::presence::{status_description, status_name};
use aspen_client_io::{Io, Profile};
use aspen_gpui::Root;
use aspen_gpui::settings::Section;
use aspen_wire::user::UserOnlineStatus;
use aspen_wire::{ChannelId, MessageId};
use futures::future::LocalBoxFuture;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::*;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The text system the app draws with on this platform, over the system's fonts.
#[cfg(target_os = "macos")]
fn text_system() -> Arc<dyn PlatformTextSystem> {
    Arc::new(gpui_platform_apple::AppleTextSystem::new())
}

#[cfg(not(target_os = "macos"))]
fn text_system() -> Arc<dyn PlatformTextSystem> {
    Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("Noto Sans"))
}

/// A headless app with the client's fonts and icons, the network answering in real time.
pub fn app() -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        text_system(),
        Arc::new(aspen_gpui::icons::Assets),
        || {
            gpui_kit::platform::current_headless_renderer()
                .map(|renderer| renderer.map(|renderer| renderer as _))
        },
    );
    // The network answers on its own threads, in real time.
    cx.allow_parking();
    // Each window writes its accessibility from the start, so a debug build panics on a stop of
    // Tab with no node anywhere a driver goes (`A11y::note_unexposed_stop`). A release build, which
    // the budget driver times with accessibility off and then on, is left as a platform leaves it.
    if cfg!(debug_assertions) {
        cx.read_accessibility();
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        aspen_gpui::fonts::install(cx).unwrap();
        // Motion is timed on the executor's clock, which stands still here, so a dialog would
        // stay faded out; held still, each screen is captured as it settles.
        aspen_gpui::motion::hold_still(true, cx);
        // Nothing a driver does is heard, nor opens the machine's microphone or cameras; a
        // driver that measures what is played sets its own `CallAudio`.
        aspen_gpui::no_devices::install(cx);
    });
    cx
}

/// The size of the windows the drivers open, wide enough for the medium layout.
pub const WINDOW: Size<Pixels> = size(px(1100.), px(720.));

/// Opens a fresh install's window, answers its age question, chooses the deployment at `origin`,
/// and signs in as `name` with `support::PASSWORD`, returning once the sign-in form is gone.
pub fn sign_in(cx: &mut HeadlessAppContext, io: &Io, origin: &str, name: &str) -> AnyWindowHandle {
    sign_in_at(cx, io, origin, name, WINDOW)
}

/// [`sign_in`] in a window of `window_size`. The headless platform does not tell a window it was
/// resized, so a layout that needs another size is opened at it.
pub fn sign_in_at(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    name: &str,
    window_size: Size<Pixels>,
) -> AnyWindowHandle {
    sign_in_over(
        cx,
        io,
        origin,
        name,
        Rc::new(MemoryStorage::default()),
        window_size,
    )
}

/// [`sign_in_at`] on a device whose storage is `storage`, which the driver may have written
/// before and read afterwards.
pub fn sign_in_over(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    name: &str,
    storage: Rc<dyn Storage>,
    window_size: Size<Pixels>,
) -> AnyWindowHandle {
    let profile = Profile {
        storage,
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    };
    sign_in_into(cx, io, origin, name, profile, window_size)
}

/// A fresh install's profile, holding nothing, in memory.
pub fn fresh_profile() -> Profile {
    Profile {
        storage: Rc::new(MemoryStorage::default()),
        vault: Some(Rc::new(Kept::default())),
        page_origin: None,
    }
}

/// [`sign_in_at`] on a device that keeps what `profile` holds, which the driver may open the app
/// over again afterwards, as a restart would.
pub fn sign_in_into(
    cx: &mut HeadlessAppContext,
    io: &Io,
    origin: &str,
    name: &str,
    profile: Profile,
    window_size: Size<Pixels>,
) -> AnyWindowHandle {
    let window = open_at(cx, io, profile, window_size);
    answer_yes(cx, window);
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::deployment_url_label())
            .is_some()
    });
    type_into(cx, window, &tr::deployment_url_label(), origin);
    click_label(cx, window, &tr::r#continue());
    settle(cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_some()
    });
    type_into(cx, window, &tr::username_label(), name);
    type_into(cx, window, &tr::password_label(), super::PASSWORD);
    cx.update_window(window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    settle(cx, window, |window| {
        window.try_find_by_label(&tr::username_label()).is_none()
    });
    window
}

/// Answers yes to the age question `window` asks.
pub fn answer_yes(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::age_gate::question())
            .is_some()
    });
    click_label(cx, window, &tr::age_gate::yes());
}

/// Opens a window of the app over `profile`.
pub fn open(cx: &mut HeadlessAppContext, io: &Io, profile: Profile) -> AnyWindowHandle {
    open_at(cx, io, profile, WINDOW)
}

/// [`open`] at `window_size`.
pub fn open_at(
    cx: &mut HeadlessAppContext,
    io: &Io,
    profile: Profile,
    window_size: Size<Pixels>,
) -> AnyWindowHandle {
    cx.open_window(window_size, |window, cx| {
        let root = cx.new(|cx| Root::new(io.clone(), profile, window, cx));
        cx.new(|cx| base::Root::new(root, window, cx))
    })
    .unwrap()
    .into()
}

/// Hands the app in `window` the link `url`, as the system does one it opens.
pub fn open_app_link(cx: &mut HeadlessAppContext, window: AnyWindowHandle, url: &str) {
    cx.update_window(window, |_, window, cx| {
        let base = window
            .root::<base::Root>()
            .flatten()
            .expect("the window's root");
        let root = base
            .read(cx)
            .view()
            .clone()
            .downcast::<Root>()
            .expect("the app's root");
        root.update(cx, |root, cx| root.open_link(url.to_owned(), window, cx));
    })
    .unwrap();
}

/// The rail's entry for the DMs, named "Direct messages" and then what is unread in them.
pub fn dms_entry(window: &Window) -> Option<ElementSnapshot> {
    window
        .find_all_by_role(Role::Link)
        .into_iter()
        .find(|link| {
            link.label()
                .is_some_and(|label| label.starts_with(&tr::dms::label()))
        })
}

/// Opens the DMs from the rail, and waits for their list.
pub fn open_dms(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    settle(cx, window, |window| dms_entry(window).is_some());
    cx.update_window(window, |_, window, cx| {
        let entry = dms_entry(window).expect("the rail's DMs entry");
        click(window, &entry, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        dms_entry(window).is_some_and(|entry| entry.selected() == Some(true))
            && window.try_find_by_label(&tr::dms::new_message()).is_some()
    });
}

/// The page address of what `window` shows ([`Root::shown_path`]), as the web build's address
/// bar would hold it.
pub fn shown_path(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, cx| {
        let base = window
            .root::<base::Root>()
            .flatten()
            .expect("the window's root");
        let root = base
            .read(cx)
            .view()
            .clone()
            .downcast::<Root>()
            .expect("the app's root");
        root.read(cx).shown_path(cx)
    })
    .unwrap()
}

/// Saved sign-ins kept in memory, read by every window opened over it.
#[derive(Default)]
pub struct Kept(RefCell<Option<String>>);

impl VaultBackend for Kept {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
        let read = VaultRead::Ok(self.0.borrow().clone());
        Box::pin(async move { read })
    }

    fn write(&self, contents: String) -> LocalBoxFuture<'static, bool> {
        *self.0.borrow_mut() = Some(contents);
        Box::pin(async { true })
    }
}

/// A device with no secure storage.
pub struct Refusing;

impl VaultBackend for Refusing {
    fn read(&self) -> LocalBoxFuture<'static, VaultRead> {
        Box::pin(async { VaultRead::Unavailable })
    }

    fn write(&self, _: String) -> LocalBoxFuture<'static, bool> {
        Box::pin(async { false })
    }
}

/// Clicks the middle of the element labelled `label` as a person aims at it: the pointer moves
/// onto it first, and where that moves it (a grouped row showing its time under the block it
/// ends with, in a list pinned to its end), the press follows it to where it is drawn then. It
/// is followed by its path, since the pointer over it may open something of the same name (a
/// submenu, named for the item it opens from).
pub fn click_label(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let aimed = window.find_by_label(label);
        let mut at = aimed.bounds().center();
        for _ in 0..4 {
            window.pointer_move(at, None, cx);
            let Some(drawn) = window
                .find_all_by_label(label)
                .into_iter()
                .find(|found| found.path() == aimed.path())
                .map(|found| found.bounds().center())
            else {
                break;
            };
            if drawn == at {
                break;
            }
            at = drawn;
        }
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
}

/// Scrolls by the wheel until the element labelled `label` lies inside the innermost scroll view
/// holding it, or inside the window where none is observed, as a person would before clicking
/// it: the signed-out screens and the dialogs run past a short window.
pub fn reveal(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    for _ in 0..80 {
        let step = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let target = window.find_all_by_label(label).into_iter().next()?;
                let shown = Bounds::new(point(px(0.), px(0.)), window.viewport_size());
                let inside = window
                    .find_all_by_role(Role::ScrollView)
                    .into_iter()
                    .filter(|view| target.path().starts_with(view.path()))
                    .max_by_key(|view| view.path().len())
                    .map_or(shown, |view| view.bounds().intersect(&shown));
                let at = target.bounds().center();
                let step = if at.y > inside.bottom() - px(16.) {
                    -120.
                } else if at.y < inside.top() + px(16.) {
                    120.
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
    panic!("{label} never scrolled into view");
}

/// The one element labelled `label` whose role is `role`, where another element shares the name:
/// a category's heading and the button inside it that folds the category are both named by it.
pub fn find_with_role(window: &Window, label: &str, role: Role) -> ElementSnapshot {
    let mut found: Vec<ElementSnapshot> = window
        .find_all_by_label(label)
        .into_iter()
        .filter(|element| element.role() == Some(role))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "{} elements labelled {label:?} with the role {role:?}",
        found.len()
    );
    found.remove(0)
}

/// Asserts the dialogs shown offer no button that only closes them (client/AGENTS.md, Menus and
/// modals): no Cancel, and no Close but each dialog's X.
pub fn no_close_only_buttons(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, _| {
        assert!(
            window.try_find_by_label(&tr::cancel()).is_none(),
            "a dialog offers Cancel"
        );
        let x = ElementId::Name("close".into());
        for close in window.find_all_by_label(&tr::close()) {
            assert!(
                close.path().last() == Some(&x),
                "a dialog offers Close beside its X: {:?}",
                close.path()
            );
        }
    })
    .unwrap();
}

/// Puts the pointer over the newest message of `channel`, the row just above its message box, so
/// its actions show.
pub fn hover_newest(cx: &mut HeadlessAppContext, window: AnyWindowHandle, channel: &str) {
    cx.update_window(window, |_, window, cx| {
        let composer = message_box(window, channel)
            .expect("the channel's message box")
            .bounds();
        let over = point(composer.center().x, composer.origin.y - px(66.));
        window.pointer_move(over, None, cx);
    })
    .unwrap();
    settle(cx, window, |window| {
        window
            .try_find_by_label(&tr::more_message_actions())
            .is_some()
    });
}

/// Focuses the input labelled `label` and types `text` into it.
pub fn type_into(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        let input = window.find_by_label(label);
        click(window, &input, cx);
        window.input(text, cx);
    })
    .unwrap();
}

/// Clicks the middle of `element`, found by its label, since controls of one kind share their
/// element ids.
pub fn click(window: &mut Window, element: &ElementSnapshot, cx: &mut App) {
    click_at(window, element.bounds().center(), cx);
}

/// Clicks at `position`, the pointer moved there first.
pub fn click_at(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    window.pointer_move(position, None, cx);
    window.pointer_down(position, MouseButton::Left, cx);
    window.pointer_up(position, MouseButton::Left, cx);
}

/// Clicks a thread's `summary` on its count: the message beneath, if the pointer was over it, has
/// its actions over the rest of the line.
pub fn click_summary(window: &mut Window, summary: &ElementSnapshot, cx: &mut App) {
    let bounds = summary.bounds();
    click_at(
        window,
        point(bounds.left() + px(24.), bounds.center().y),
        cx,
    );
}

/// Double clicks the middle of `element`.
pub fn double_click(window: &mut Window, element: &ElementSnapshot, cx: &mut App) {
    double_click_at(window, element.bounds().center(), cx);
}

/// Double clicks at `position`: two presses, the second counted as the platform counts a double
/// click's.
pub fn double_click_at(window: &mut Window, position: Point<Pixels>, cx: &mut App) {
    window.pointer_move(position, None, cx);
    for click_count in 1..=2 {
        let modifiers = window.modifiers();
        window.dispatch_event(
            MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(
            MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    }
}

/// Runs the app, real time passing, until `done` holds of a rendered frame.
pub fn settle(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    done: impl FnMut(&mut Window) -> bool,
) {
    settle_on(cx, window, "the screen", done);
}

/// [`settle`], naming `what` it waits on when it times out: "{what} did not settle".
pub fn settle_on(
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
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "{what} did not settle"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Scrolls the scroller `scroller` finds, by the wheel, until the first element labelled `label`
/// lies inside it, as a person would before clicking it. Waits for both to be drawn first.
pub fn reveal_in(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    label: &str,
    scroller: impl Fn(&mut Window) -> Option<ElementSnapshot>,
) {
    reveal_where(
        cx,
        window,
        label,
        |window| window.find_all_by_label(label).into_iter().next(),
        scroller,
    );
}

/// Shows `section` of Settings, which is open, by pressing its tab, going back to the list first
/// where one pane shows a section in its place.
pub fn show_section(cx: &mut HeadlessAppContext, window: AnyWindowHandle, section: Section) {
    let tab = section.tab_id();
    settle_on(cx, window, "Settings", |window| {
        window.try_find(Section::Account.tab_id()).is_some()
            || window.try_find("settings-back").is_some()
    });
    for id in ["settings-back".into(), tab.clone()] {
        cx.update_window(window, |_, window, cx| {
            if let Some(button) = window.try_find(id) {
                click(window, &button, cx);
            }
            window.render_frame(cx);
        })
        .unwrap();
    }
    settle_on(cx, window, &format!("{tab}'s section"), |window| {
        window
            .try_find("settings")
            .is_some_and(|panel| panel.label() == Some(section.name().as_str()))
    });
}

/// The headings a screen reader moves between in `section` of Settings, each by its text and
/// level, among the others it has: the section's own name, of level 3 under the window's and
/// Settings' own, and the groups of a section that has them, of level 4.
pub fn section_headings(section: Section) -> Vec<(String, usize)> {
    std::iter::once((section.name(), 3))
        .chain(match section {
            Section::Account => Some((tr::accounts::heading(), 4)),
            Section::Privacy => Some((tr::blocking::blocked_users(), 4)),
            Section::Notifications
            | Section::Accessibility
            | Section::Audio
            | Section::Appearance
            | Section::Messages
            | Section::Language
            | Section::Fonts
            | Section::Desktop
            | Section::OtherServers
            | Section::Developer => None,
        })
        .collect()
}

/// Shows `section` of Settings and scrolls the control labelled `label` into view in it.
pub fn reveal_in_settings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    section: Section,
    label: &str,
) {
    show_section(cx, window, section);
    reveal_in(cx, window, label, |window| window.try_find("settings"));
}

/// Shows `section` of Settings and chooses `name` from the menu that its button `button` opens.
pub fn choose_in_settings(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    section: Section,
    button: &'static str,
    name: &str,
) {
    show_section(cx, window, section);
    reveal_where(
        cx,
        window,
        button,
        |window| window.try_find(button),
        |window| window.try_find("settings"),
    );
    cx.update_window(window, |_, window, cx| {
        let button = window.find(button);
        click(window, &button, cx);
    })
    .unwrap();
    click_menu_item(cx, window, name);
}

/// Waits until the dropdown labelled `label` says that `value` is chosen.
pub fn chosen(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str, value: &str) {
    settle_on(
        cx,
        window,
        &format!("{value} chosen of {label}"),
        |window| {
            window
                .find_all_by_label(label)
                .iter()
                .any(|dropdown| dropdown.description() == Some(value))
        },
    );
}

/// Chooses the language named `name` in Settings, which is open.
pub fn choose_language(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    choose_in_settings(
        cx,
        window,
        Section::Language,
        "settings-language-choice",
        name,
    );
}

/// [`reveal_in`] for the element `target` finds, which `what` names in a failure.
pub fn reveal_where(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    what: &str,
    target: impl Fn(&Window) -> Option<ElementSnapshot>,
    scroller: impl Fn(&mut Window) -> Option<ElementSnapshot>,
) {
    settle(cx, window, |window| {
        scroller(window).is_some() && target(window).is_some()
    });
    // However long the scroller has grown, it is followed for as long as the target comes nearer.
    let mut nearest = Pixels::MAX;
    let mut stalled = 0;
    // Where the target stood before the last step, which moves it unless the scroller is at its end.
    let mut stood = None;
    while stalled < 10 {
        let apart = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let inside = scroller(window)?.bounds();
                let target = target(window)?.bounds();
                let at = target.center();
                let whole = target.size.height + px(32.) < inside.size.height;
                // The whole of it, a dialog being its window's size and its card a little less,
                // or its middle where it is too tall.
                let (foot, head) = if whole {
                    (target.bottom(), target.top())
                } else {
                    (at.y, at.y)
                };
                let step = if foot > inside.bottom() - px(16.) {
                    -80.
                } else if head < inside.top() + px(16.) {
                    80.
                } else {
                    return None;
                };
                if stood.replace(at.y) == Some(at.y) && inside.contains(&at) {
                    return None;
                }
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
                Some((at.y - inside.center().y).abs())
            })
            .unwrap();
        let Some(apart) = apart else {
            return;
        };
        if apart < nearest {
            nearest = apart;
            stalled = 0;
        } else {
            stalled += 1;
        }
        cx.run_until_parked();
    }
    panic!("{what} never scrolled into view");
}

/// The topmost dialog's surface, for [`reveal_where`]: the dialog's name is on its layer, which
/// covers the window.
pub fn dialog_surface(window: &mut Window) -> Option<ElementSnapshot> {
    let dialog = window.find_all_by_role(Role::Dialog).pop()?;
    let layer = dialog.path().last()?.clone();
    window.within(layer).try_find("surface")
}

/// Whether `element` lies inside the element whose id is the name `id`, or the name `id` with
/// a number.
pub fn within(element: &ElementSnapshot, id: &str) -> bool {
    element.path().iter().any(|on| match on {
        ElementId::Name(name) => name.as_ref() == id,
        ElementId::NamedInteger(name, _) => name.as_ref() == id,
        _ => false,
    })
}

/// Which side of what opened it a dialog shows on (`Dialog::beside` and `Dialog::beside_end`).
#[derive(Debug, Clone, Copy)]
pub enum Beside {
    /// Below it at its start, or above it where there is no room below: a menu's or a tag's
    /// card (`placement="bottom start"`).
    Below,
    /// At its end, centred on it, or at its start where there is no room at its end: a list
    /// row's card (`placement="end"`).
    End,
}

/// Asserts that the open dialog shown beside `opener` (a point being bounds of no size) is where
/// `gpui_base::Positioner::side` puts it on the side `beside` names, and where neither that side
/// nor the opposite one has room for all of it, whole within the window, which is the
/// positioner's clamp. The end is the right in a language read left to right.
pub fn assert_beside(window: &Window, opener: Bounds<Pixels>, beside: Beside, cx: &App) {
    // The dialog's name is on its layer, which covers the window; its surface is what was placed.
    let card = window.find("surface").bounds();
    let viewport = window.viewport_size();
    let gap = px(8.);
    let within = card.top() >= px(0.)
        && card.bottom() <= viewport.height
        && card.left() >= px(0.)
        && card.right() <= viewport.width;
    let placed = match beside {
        Beside::Below => {
            let below = card.top() >= opener.bottom() && card.top() - opener.bottom() <= gap;
            let above = card.bottom() <= opener.top() && opener.top() - card.bottom() <= gap;
            let fits_below = opener.bottom() + gap + card.size.height <= viewport.height;
            let fits_above = card.size.height + gap <= opener.top();
            let sided = if fits_below || fits_above {
                below || above
            } else {
                within
            };
            sided && (card.left() - opener.left()).abs() <= gap
        }
        Beside::End => {
            let right = card.left() >= opener.right() && card.left() - opener.right() <= gap;
            let left = card.right() <= opener.left() && opener.left() - card.right() <= gap;
            let fits_right = opener.right() + gap + card.size.width <= viewport.width;
            let fits_left = card.size.width + gap <= opener.left();
            let (end, fits_end, start, fits_start) = if base::LayoutDirection::global(cx).is_rtl() {
                (left, fits_left, right, fits_right)
            } else {
                (right, fits_right, left, fits_left)
            };
            let sided = if fits_end {
                end
            } else if fits_start {
                start
            } else {
                within
            };
            // Centred on the opener, or, where the window's edge holds it in, still beside the
            // whole of it.
            let centred = (card.center().y - opener.center().y).abs() <= px(1.)
                || (within && card.top() <= opener.top() && card.bottom() >= opener.bottom());
            sided && centred
        }
    };
    assert!(
        placed,
        "the dialog {card:?} is not {beside:?} {opener:?} in a window of {viewport:?}"
    );
}

/// The element labelled `label` inside the element `scope` names, while one shows.
pub fn in_scope(window: &Window, scope: &str, label: &str) -> Option<ElementSnapshot> {
    window
        .find_all_by_label(label)
        .into_iter()
        .find(|element| within(element, scope))
}

/// Waits for the element labelled `label` inside the element `scope` names, and clicks it.
pub fn click_within(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    scope: &str,
    label: &str,
) {
    shows_within(cx, window, scope, label);
    cx.update_window(window, |_, window, cx| {
        let element = in_scope(window, scope, label).unwrap();
        click(window, &element, cx);
    })
    .unwrap();
}

pub fn shows_within(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    scope: &str,
    label: &str,
) {
    settle_on(cx, window, &format!("{label} in {scope}"), |window| {
        in_scope(window, scope, label).is_some()
    });
}

/// Has `window` write its accessibility, which it does only while something reads it: an adapter
/// that asks for it once, as a screen reader connecting does, and reads nothing more.
pub fn write_accessibility(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let attached = cx
        .update_window(window, |_, window, _| {
            window.attach_a11y_adapter(|callbacks| {
                std::thread::spawn(move || {
                    let _ = (callbacks.activation)();
                    // Kept for as long as the window, so the adapter never reads as gone.
                    std::mem::forget(callbacks.deactivation);
                });
                Box::new(|_| {})
            })
        })
        .unwrap();
    assert!(attached, "the window takes an adapter");
    settle(cx, window, |window| window.is_a11y_active());
}

/// The accessibility `window` last wrote (`write_accessibility`), as GPUI's inspector shows it.
pub fn accessibility(window: &Window) -> serde_json::Value {
    let tree = window.debug_a11y_tree_json();
    serde_json::from_str(&tree.expect("the window's accessibility tree")).unwrap()
}

/// Runs the app, real time passing, for `duration`: for what arrives with no sign to wait on.
pub fn linger(cx: &mut HeadlessAppContext, window: AnyWindowHandle, duration: Duration) {
    let started = Instant::now();
    settle(cx, window, |_| started.elapsed() >= duration);
}

pub fn save(cx: &mut HeadlessAppContext, window: AnyWindowHandle, directory: &Path, name: &str) {
    let image = cx.capture_screenshot(window).unwrap();
    let path = directory.join(format!("{name}.png"));
    image.save(&path).unwrap();
    println!("saved {}", path.display());
}

/// Which message box a driver means. Every box is labelled `tr::message_label()`, as the
/// TypeScript client's is, and told apart by its placeholder, which only this module writes
/// (`drivers_find_message_boxes_by_placeholder` refuses one written anywhere else).
#[derive(Clone, Copy, Debug)]
pub enum BoxOf<'a> {
    /// The box of the channel named so.
    Channel(&'a str),
    /// The box of the DM titled so.
    Dm(&'a str),
    /// A thread's box.
    Thread,
}

impl BoxOf<'_> {
    pub fn placeholder(self) -> String {
        match self {
            BoxOf::Channel(name) => tr::message_placeholder(name),
            BoxOf::Dm(title) => tr::dms::placeholder(title),
            BoxOf::Thread => tr::threads::placeholder(),
        }
    }
}

impl<'a> From<&'a str> for BoxOf<'a> {
    fn from(channel: &'a str) -> Self {
        BoxOf::Channel(channel)
    }
}

impl<'a> From<&'a String> for BoxOf<'a> {
    fn from(channel: &'a String) -> Self {
        BoxOf::Channel(channel)
    }
}

/// The message box `of` names (a channel's name, or a [`BoxOf`]), while one shows.
pub fn message_box<'a>(window: &Window, of: impl Into<BoxOf<'a>>) -> Option<ElementSnapshot> {
    let placeholder = of.into().placeholder();
    window
        .find_all_by_label(&tr::message_label())
        .into_iter()
        .find(|field| field.placeholder() == Some(placeholder.as_str()))
}

/// Whether `element` is a message box. Its label, "Message" in English, is also the label of the
/// buttons and menu items that start a DM, so a driver looking for those passes over the boxes.
pub fn is_message_box(element: &ElementSnapshot) -> bool {
    element.role() == Some(Role::MultilineTextInput)
        && element.label() == Some(tr::message_label().as_str())
}

/// Closes every toast showing, as a person closes one lying over what they press next: a toast
/// drops in over the top of the pane it shows in. Its timeout and its closing run on the
/// executor's clock, which stands still here, so the clock is moved past the closing, until when
/// the closing toast still takes presses.
pub fn clear_toasts(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.clear_notifications(cx))
        .unwrap();
    cx.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

/// An empty window, brought to the front to put the app's behind it.
pub struct Elsewhere;

impl Render for Elsewhere {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Turns the system's notifications on in Settings, saving it as `settings` in `directory`,
/// then closes it.
pub fn turn_on_notifications(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    directory: &Path,
) {
    click_label(cx, window, &tr::settings::title());
    let desktop = tr::notifications::desktop();
    reveal_in_settings(cx, window, Section::Notifications, &desktop);
    click_label(cx, window, &desktop);
    settle(cx, window, |window| {
        window.find_by_label(&desktop).checked() == Some(true)
    });
    save(cx, window, directory, "settings");
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    settle(cx, window, |window| {
        window.find_all_by_label(&desktop).is_empty()
    });
}

/// What the status menu's row for `status`, which is not the one in force, is read as: its name
/// and what choosing it does.
pub fn status_choice(status: UserOnlineStatus) -> String {
    let does = status_description(status).expect("a status that says what it does");
    format!("{}, {does}", status_name(status))
}

/// The menu item named `name`, said alone or followed by what it is set to, as a submenu with a
/// detail is ("Notifications, All messages"), while one shows.
pub fn menu_item(window: &Window, name: &str) -> Option<ElementSnapshot> {
    let detailed = format!("{name}, ");
    window.elements().into_iter().find(|element| {
        matches!(
            element.role(),
            Some(Role::MenuItem | Role::MenuItemCheckBox | Role::MenuItemRadio)
        ) && element
            .label()
            .is_some_and(|label| label == name || label.starts_with(&detailed))
    })
}

/// Waits for the menu item named `name` ([`menu_item`]), then clicks it.
pub fn click_menu_item(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    settle_on(cx, window, &format!("the menu item {name}"), |window| {
        menu_item(window, name).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let item = menu_item(window, name).expect("the menu item");
        click(window, &item, cx);
    })
    .unwrap();
}

/// The tab of community settings labelled `label`, while the settings show. The member pane and
/// its heading are labelled "Members" too, so a tab is looked for among the settings' tabs alone.
pub fn community_tab(window: &Window, label: &str) -> Option<ElementSnapshot> {
    window
        .find_all_by_label(label)
        .into_iter()
        .find(|element| within(element, "community-settings-tabs"))
}

/// Waits for the tab of community settings labelled `label`, then clicks it.
pub fn click_community_tab(cx: &mut HeadlessAppContext, window: AnyWindowHandle, label: &str) {
    settle_on(cx, window, &format!("the settings tab {label}"), |window| {
        community_tab(window, label).is_some()
    });
    cx.update_window(window, |_, window, cx| {
        let tab = community_tab(window, label).expect("the tab");
        click(window, &tab, cx);
    })
    .unwrap();
}

/// Where the newest message's last line of text is, `into` it, in the conversation whose message
/// box `of` names: its body's column starts 5rem past the end of the channel list (whose resize
/// edge lies on it), and its last line ends a little above the box.
pub fn newest_text<'a>(
    window: &mut Window,
    of: impl Into<BoxOf<'a>>,
    into: Pixels,
) -> Point<Pixels> {
    let composer = message_box(window, of)
        .expect("the conversation's message box")
        .bounds();
    let edge = window
        .within("sidebar")
        .find("pane-edge")
        .bounds()
        .center()
        .x;
    point(edge + px(80.) + into, composer.origin.y - px(66.))
}

/// Whether the message box `of` names shows.
pub fn shows_box<'a>(window: &Window, of: impl Into<BoxOf<'a>>) -> bool {
    message_box(window, of).is_some()
}

/// Clicks the message box `of` names, which must show.
pub fn click_box<'a>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    of: impl Into<BoxOf<'a>>,
) {
    let of = of.into();
    cx.update_window(window, |_, window, cx| {
        let field = message_box(window, of).unwrap_or_else(|| panic!("no message box of {of:?}"));
        click(window, &field, cx);
    })
    .unwrap();
}

/// Focuses the message box `of` names and types `text` into it.
pub fn type_into_box<'a>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    of: impl Into<BoxOf<'a>>,
    text: &str,
) {
    click_box(cx, window, of);
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
}

/// What the message box `of` names holds; empty while none shows.
pub fn box_value<'a>(window: &Window, of: impl Into<BoxOf<'a>>) -> String {
    message_box(window, of)
        .and_then(|field| field.value().map(str::to_owned))
        .unwrap_or_default()
}

/// The message box of one channel.
pub struct Screen<'a> {
    pub of: BoxOf<'a>,
}

impl Screen<'_> {
    pub fn value(&self, cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> String {
        settle(cx, window, |_| true);
        cx.update_window(window, |_, window, _| box_value(window, self.of))
            .unwrap()
    }

    /// Waits for the box to empty, which it does once the deployment takes the message.
    pub fn wait_empty(&self, cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        settle(cx, window, |window| box_value(window, self.of).is_empty());
    }
}

pub fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

/// Types `text` where the focus is, a key at a time. Each is its own update, as each is from the
/// platform, so the box is told of each edit before the next: what an emoticon becomes depends on
/// the one character just typed.
pub fn input(cx: &mut HeadlessAppContext, window: AnyWindowHandle, text: &str) {
    for character in text.chars() {
        cx.update_window(window, |_, window, cx| {
            window.input(&character.to_string(), cx)
        })
        .unwrap();
    }
}

/// Pastes `text` where the focus is: one edit, as long text reaches the box.
pub fn paste(cx: &mut HeadlessAppContext, window: AnyWindowHandle, text: &str) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned())));
    press(cx, window, "secondary-v");
}

/// Empties the message box `of` names, focusing it first: opening a channel leaves the focus
/// where it was, as the TypeScript client does.
///
/// `secondary` is the platform's command key: Ctrl, and ⌘ on macOS, where Ctrl-A moves to the
/// line's start.
pub fn clear_box<'a>(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    of: impl Into<BoxOf<'a>>,
) {
    click_box(cx, window, of);
    press(cx, window, "secondary-a");
    press(cx, window, "backspace");
}

/// The wheel turned over the conversation's messages by `pixels`, up when positive.
pub fn wheel(window: &Window, pixels: f32) -> PlatformInput {
    PlatformInput::Scroll(ScrollEvent {
        position: window
            .find(SharedString::from("messages"))
            .bounds()
            .center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(pixels))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    })
}

/// The id `channel`'s row in the channel list is drawn as.
pub fn channel_row(channel: ChannelId) -> SharedString {
    format!("channel-{}", channel.0).into()
}

/// Whether the channel list shows `channel`'s row.
pub fn lists(window: &Window, channel: ChannelId) -> bool {
    !window.find_all(channel_row(channel)).is_empty()
}

/// Opens `channel` from the channel list, once it is listed.
pub fn open_channel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, channel: ChannelId) {
    settle_on(cx, window, "the channel list", |window| {
        lists(window, channel)
    });
    cx.update_window(window, |_, window, cx| {
        let row = window.find(channel_row(channel));
        click(window, &row, cx);
    })
    .unwrap();
}

/// The id the channel list is drawn with (`home::channels`).
const CHANNEL_LIST: &str = "channels";

/// The channel list's row labelled `name`, while one is listed. The name alone can also find the
/// open channel's heading.
pub fn listed_channel(window: &Window, name: &str) -> Option<ElementSnapshot> {
    in_scope(window, CHANNEL_LIST, name)
}

/// Waits until the channel list has a row labelled `name`.
pub fn shows_channel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    shows_within(cx, window, CHANNEL_LIST, name);
}

/// Waits for the channel list's row labelled `name`, and opens it.
pub fn click_channel(cx: &mut HeadlessAppContext, window: AnyWindowHandle, name: &str) {
    click_within(cx, window, CHANNEL_LIST, name);
}

/// The conversation's row of `message`, where one is drawn.
pub fn message_row(window: &Window, message: MessageId) -> Option<ElementSnapshot> {
    window
        .find_all(SharedString::from(format!("message-{message}")))
        .into_iter()
        .next()
}

/// Whether the row of `message` lies in view.
pub fn in_view(window: &Window, message: MessageId) -> bool {
    let list = window.try_find(SharedString::from("messages"));
    list.zip(message_row(window, message))
        .is_some_and(|(list, row)| row.bounds().intersects(&list.bounds()))
}
