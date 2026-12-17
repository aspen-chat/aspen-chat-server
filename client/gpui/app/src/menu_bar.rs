//! The menu bar every Mac app has, as the Electron app's default menu offers it on macOS: the app
//! menu (About, Settings, Services, Hide, Hide Others, Show All, Quit), File's Close Window, Edit's
//! Undo, Redo, Cut, Copy, Paste, and Select All, View's zoom steps and full screen, and Window's
//! Minimize and Zoom, in the reader's language and set again when it changes.
//!
//! What acts on the window (About, Settings, Close Window, the zoom, full screen, Minimize, Zoom)
//! is handled by [`crate::Root`] ([`on_window_actions`]), so it is greyed out where the window
//! cannot take it: About and Settings while no account is signed in, everything while the window
//! is hidden. What acts on the app (Hide, Hide Others, Show All, Quit) is handled here, so Quit
//! works with the window in the Dock. Edit's items are the inputs' own actions, given to the one
//! focused, with the shortcuts the inputs bind.

use crate::zoom::{self, Step};
use aspen_client_core::i18n::tr;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::*;

actions!(
    menu_bar,
    [
        About,
        OpenSettings,
        HideApp,
        HideOthers,
        ShowAll,
        Quit,
        CloseWindow,
        ActualSize,
        ZoomIn,
        ZoomOut,
        ToggleFullScreen,
        Minimize,
        ZoomWindow,
    ]
);

/// Set once the menu bar is shown, so a change of language shows it again.
struct Installed;

impl Global for Installed {}

/// The menus, in the language shown. macOS titles the app menu with the bundle's name whatever
/// it is given.
pub fn menus() -> Vec<Menu> {
    let mut view = Vec::new();
    if zoom::AVAILABLE {
        view.extend([
            MenuItem::action(tr::menu_bar::actual_size(), ActualSize),
            MenuItem::action(tr::menu_bar::zoom_in(), ZoomIn),
            MenuItem::action(tr::menu_bar::zoom_out(), ZoomOut),
            MenuItem::separator(),
        ]);
    }
    view.push(MenuItem::action(
        tr::menu_bar::full_screen(),
        ToggleFullScreen,
    ));
    vec![
        Menu::new(tr::app_name()).items([
            MenuItem::action(tr::about::heading(), About),
            MenuItem::separator(),
            MenuItem::action(tr::menu_bar::settings(), OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu(tr::menu_bar::services(), SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(tr::desktop_background::hide(), HideApp),
            MenuItem::action(tr::menu_bar::hide_others(), HideOthers),
            MenuItem::action(tr::menu_bar::show_all(), ShowAll),
            MenuItem::separator(),
            MenuItem::action(tr::desktop_background::quit(), Quit),
        ]),
        Menu::new(tr::menu_bar::file())
            .items([MenuItem::action(tr::menu_bar::close_window(), CloseWindow)]),
        Menu::new(tr::menu_bar::edit()).items([
            MenuItem::os_action(tr::menu_bar::undo(), Undo, OsAction::Undo),
            MenuItem::os_action(tr::menu_bar::redo(), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(tr::menu_bar::cut(), Cut, OsAction::Cut),
            MenuItem::os_action(tr::menu_bar::copy(), Copy, OsAction::Copy),
            MenuItem::os_action(tr::menu_bar::paste(), Paste, OsAction::Paste),
            MenuItem::os_action(tr::menu_bar::select_all(), SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(tr::menu_bar::view()).items(view),
        Menu::new(tr::menu_bar::window()).items([
            MenuItem::action(tr::menu_bar::minimize(), Minimize),
            MenuItem::action(tr::menu_bar::zoom(), ZoomWindow),
        ]),
    ]
}

/// The shortcuts macOS's menus show and take, as its own apps have them. The zoom's keys are
/// `zoom`'s, which take them before any binding; they are bound here too so the menu shows them.
fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-0", ActualSize, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]
}

/// Shows the menu bar and takes the actions that act on the app: called as the macOS app opens.
pub fn install(cx: &mut App) {
    cx.bind_keys(bindings());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| {
        // The app's one window, hidden or not, asks before quitting while messages still send.
        match cx.windows().into_iter().next() {
            Some(window) => {
                let _ = window.update(cx, |_, window, cx| crate::background::quit(window, cx));
            }
            None => cx.quit(),
        }
    });
    cx.set_global(Installed);
    cx.set_menus(menus());
}

/// Shows the menu bar again in the language now shown, where it is shown.
pub(crate) fn refresh(cx: &mut App) {
    if cx.has_global::<Installed>() {
        cx.set_menus(menus());
    }
}

/// Takes the actions that act on the window, on `root`, the element of the window's root. About
/// and Settings are the account in front's, which [`crate::Root`] takes while one is signed in.
pub(crate) fn on_window_actions<E: InteractiveElement>(root: E) -> E {
    root.on_action(|_: &CloseWindow, window, cx| {
        // As the title bar's close button does: hidden where the app keeps running.
        if crate::background::close_requested(window, cx) {
            window.remove_window();
        }
    })
    .on_action(|_: &ActualSize, window, cx| step(Step::Normal, window, cx))
    .on_action(|_: &ZoomIn, window, cx| step(Step::In, window, cx))
    .on_action(|_: &ZoomOut, window, cx| step(Step::Out, window, cx))
    .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
    .on_action(|_: &Minimize, window, _| window.minimize_window())
    .on_action(|_: &ZoomWindow, window, _| window.zoom_window())
}

fn step(step: Step, window: &mut Window, cx: &mut App) {
    zoom::set(zoom::stepped(window.zoom(), step), window, cx);
}

#[cfg(test)]
mod tests {
    use super::{
        About, ActualSize, CloseWindow, HideApp, HideOthers, Minimize, OpenSettings, Quit, ShowAll,
        ToggleFullScreen, ZoomIn, ZoomOut, ZoomWindow, install, on_window_actions, refresh,
    };
    use crate::background::{Keeper, Kept, Shell, Tray};
    use aspen_client_core::i18n;
    use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    use gpui_kit::{
        Action, Context, FocusHandle, InteractiveElement as _, IntoElement, OperatingSystem,
        OsAction, OwnedMenu, OwnedMenuItem, Render, Styled as _, TestAppContext, Window, div,
    };
    use std::rc::Rc;

    /// What an item of the menu bar is: its name, its action's, and the system's action it
    /// stands for; `None` for a separator, and no action for the system's submenu.
    type Item = Option<(String, Option<&'static str>, Option<&'static str>)>;

    fn os(action: OsAction) -> &'static str {
        match action {
            OsAction::Cut => "cut",
            OsAction::Copy => "copy",
            OsAction::Paste => "paste",
            OsAction::SelectAll => "select all",
            OsAction::Undo => "undo",
            OsAction::Redo => "redo",
        }
    }

    fn items(menu: &OwnedMenu) -> Vec<Item> {
        menu.items
            .iter()
            .map(|item| match item {
                OwnedMenuItem::Separator => None,
                OwnedMenuItem::SystemMenu(menu) => Some((menu.name.to_string(), None, None)),
                OwnedMenuItem::Action {
                    name,
                    action,
                    os_action,
                    ..
                } => Some((name.clone(), Some(action.name()), os_action.map(os))),
                OwnedMenuItem::Submenu(menu) => panic!("no submenu expected: {}", menu.name),
            })
            .collect()
    }

    fn item(name: &str, action: &dyn Action) -> Item {
        Some((name.to_owned(), Some(action.name()), None))
    }

    fn edit(name: &str, action: &dyn Action, system: OsAction) -> Item {
        Some((name.to_owned(), Some(action.name()), Some(os(system))))
    }

    /// The menus the Electron app's default menu offers on macOS, with Settings, in the
    /// language shown, each item's shortcut bound as macOS's own apps bind it.
    #[gpui_kit::test]
    fn the_menu_bar_offers_what_a_mac_app_offers(cx: &mut TestAppContext) {
        i18n::show(i18n::resolve("en", &[]));
        cx.update(install);
        let menus = cx.update(|cx| cx.get_menus()).expect("menus are set");
        let names: Vec<_> = menus.iter().map(|menu| menu.name.to_string()).collect();
        assert_eq!(names, ["Aspen", "File", "Edit", "View", "Window"]);
        assert_eq!(
            items(&menus[0]),
            [
                item("About Aspen", &About),
                None,
                item("Settings…", &OpenSettings),
                None,
                Some(("Services".to_owned(), None, None)),
                None,
                item("Hide Aspen", &HideApp),
                item("Hide Others", &HideOthers),
                item("Show All", &ShowAll),
                None,
                item("Quit Aspen", &Quit),
            ]
        );
        assert_eq!(items(&menus[1]), [item("Close Window", &CloseWindow)]);
        assert_eq!(
            items(&menus[2]),
            [
                edit("Undo", &Undo, OsAction::Undo),
                edit("Redo", &Redo, OsAction::Redo),
                None,
                edit("Cut", &Cut, OsAction::Cut),
                edit("Copy", &Copy, OsAction::Copy),
                edit("Paste", &Paste, OsAction::Paste),
                edit("Select All", &SelectAll, OsAction::SelectAll),
            ]
        );
        assert_eq!(
            items(&menus[3]),
            [
                item("Actual Size", &ActualSize),
                item("Zoom In", &ZoomIn),
                item("Zoom Out", &ZoomOut),
                None,
                item("Toggle Full Screen", &ToggleFullScreen),
            ]
        );
        assert_eq!(
            items(&menus[4]),
            [item("Minimize", &Minimize), item("Zoom", &ZoomWindow)]
        );
        let shortcut = |action: &dyn Action| {
            cx.update(|cx| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(action)
                    .map(|binding| {
                        binding
                            .keystrokes()
                            .iter()
                            .map(|keystroke| keystroke.unparse(OperatingSystem::Mac))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(shortcut(&OpenSettings), ["cmd-,"]);
        assert_eq!(shortcut(&HideApp), ["cmd-h"]);
        assert_eq!(shortcut(&HideOthers), ["alt-cmd-h"]);
        assert_eq!(shortcut(&Quit), ["cmd-q"]);
        assert_eq!(shortcut(&CloseWindow), ["cmd-w"]);
        assert_eq!(shortcut(&Minimize), ["cmd-m"]);
        assert_eq!(shortcut(&ToggleFullScreen), ["ctrl-cmd-f"]);

        i18n::show(i18n::resolve("es", &[]));
        cx.update(refresh);
        let menus = cx.update(|cx| cx.get_menus()).expect("menus are set");
        let names: Vec<_> = menus.iter().map(|menu| menu.name.to_string()).collect();
        assert_eq!(
            names,
            ["Aspen", "Archivo", "Edición", "Visualización", "Ventana"]
        );
        i18n::show(i18n::resolve("en", &[]));
    }

    struct Docked;

    impl Shell for Docked {
        fn kept(&self) -> Kept {
            Kept::default()
        }

        fn keep(&self, _: Kept) {}

        fn keeper(&self) -> Option<Keeper> {
            Some(Keeper::Dock)
        }

        fn show_tray(&self, _: &Tray) {}

        fn opens_at_login(&self) -> Option<bool> {
            None
        }

        fn set_opens_at_login(&self, _: bool) -> Result<(), String> {
            Err("not offered".to_owned())
        }
    }

    /// A window's root that takes the window's items, focused as the app's root holds focus
    /// within it.
    struct Taking(FocusHandle);

    impl Render for Taking {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            on_window_actions(div().track_focus(&self.0).size_full())
        }
    }

    /// The window's items act on the window it was chosen in: the zoom steps, and Close Window as
    /// the title bar's close button does, hiding it in the Dock.
    #[gpui_kit::test]
    fn the_window_items_act_on_the_window(cx: &mut TestAppContext) {
        cx.update(|cx| crate::background::install(Rc::new(Docked), cx));
        let window = cx.add_window(|window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Taking(focus)
        });
        cx.run_until_parked();
        // As a menu dispatches it: to the focused element, once the window is done updating.
        let choose = |action: Box<dyn Action>, cx: &mut TestAppContext| {
            window
                .update(cx, |_, window, cx| window.dispatch_action(action, cx))
                .unwrap();
            cx.run_until_parked();
        };
        let zoom_after = |action: Box<dyn Action>, cx: &mut TestAppContext| {
            choose(action, cx);
            window.update(cx, |_, window, _| window.zoom()).unwrap()
        };
        assert_eq!(zoom_after(Box::new(ZoomIn), cx), 1.1);
        assert_eq!(zoom_after(Box::new(ZoomIn), cx), 1.25);
        assert_eq!(zoom_after(Box::new(ZoomOut), cx), 1.1);
        assert_eq!(zoom_after(Box::new(ActualSize), cx), 1.);
        choose(Box::new(CloseWindow), cx);
        let shown = window.update(cx, |_, window, _| window.is_shown()).unwrap();
        assert!(!shown, "Close Window hides the window in the Dock");
    }
}
