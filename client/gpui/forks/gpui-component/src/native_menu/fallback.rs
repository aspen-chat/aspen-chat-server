//! Fallback popup menu for platforms without an OS-native popup (e.g. Linux).
//!
//! It renders gpui-component's drawn [`PopupMenu`] through an overlay held by
//! [`crate::Root`]. Unlike a real native menu it is clipped to the window, but it keeps
//! the [`super::NativeMenu`] API working on every platform.

use crate::root::WindowState;
use gpui::{
    App, Context, DismissEvent, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Pixels,
    Point, Render, Subscription, Window, anchored, deferred, div, px,
};

use crate::menu::{PopupMenu, PopupMenuItem};

use super::{NativeMenu, NativeMenuItem};

/// Overlay held by [`crate::Root`] that renders the active fallback popup menu, if any.
pub(crate) struct FallbackMenuOverlay {
    active: Option<ActiveMenu>,
}

struct ActiveMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    /// Aspen fork: what was focused as it opened.
    opened_from: Option<FocusHandle>,
    _subscription: Subscription,
}

impl FallbackMenuOverlay {
    pub(crate) fn new() -> Self {
        Self { active: None }
    }

    /// Build a [`PopupMenu`] from `menu` and show it anchored at `position`.
    ///
    /// `action_context` is the focus handle the selected action is dispatched
    /// to, matching the native backends (which dispatch to the window's focus).
    #[allow(dead_code)] // Only used where the native menu falls back (e.g. Linux).
    fn show(
        &mut self,
        menu: NativeMenu,
        position: Point<Pixels>,
        action_context: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let NativeMenu {
            items,
            accessibility_label,
            from_keyboard,
        } = menu;
        let opened_from = action_context.clone();
        let menu = build_popup(items, action_context, window, cx);
        menu.update(cx, |menu, cx| {
            menu.set_accessibility_label(accessibility_label);
            if from_keyboard {
                menu.select_first_item(cx);
            }
        });

        let subscription = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
            this.active = None;
            cx.notify();
        });
        menu.focus_handle(cx).focus(window, cx);

        self.active = Some(ActiveMenu {
            menu,
            position,
            opened_from,
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Aspen fork: drops the menu shown, which failed to draw, and gives the focus back to where
    /// it was opened from.
    pub(crate) fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.active.take() else {
            return;
        };
        if let Some(opened_from) = menu.opened_from {
            window.focus(&opened_from, cx);
        }
        cx.notify();
    }
}

/// Recursively build a [`PopupMenu`] entity from native menu items.
#[allow(dead_code)] // Only used where the native menu falls back (e.g. Linux).
fn build_popup(
    items: Vec<NativeMenuItem>,
    action_context: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<PopupMenu> {
    PopupMenu::build(window, cx, move |mut menu, window, cx| {
        if let Some(handle) = action_context.clone() {
            menu = menu.action_context(handle);
        }
        for item in items {
            menu = match item {
                NativeMenuItem::Separator => menu.separator(),
                NativeMenuItem::Item {
                    label,
                    disabled,
                    checked,
                    icon: Some(icon),
                    action: Some(action),
                } => menu.item(
                    PopupMenuItem::new(label)
                        .icon(*icon)
                        .action(action)
                        .disabled(disabled)
                        .checked(checked),
                ),
                NativeMenuItem::Item {
                    label,
                    disabled,
                    checked,
                    icon: None,
                    action: Some(action),
                } => menu.item(
                    PopupMenuItem::new(label)
                        .action(action)
                        .disabled(disabled)
                        .checked(checked),
                ),
                NativeMenuItem::Item { action: None, .. } => menu,
                NativeMenuItem::Submenu {
                    label,
                    disabled,
                    items,
                } => {
                    let submenu = build_popup(items, action_context.clone(), window, cx);
                    menu.item(PopupMenuItem::submenu(label, submenu).disabled(disabled))
                }
            };
        }
        menu
    })
}

impl Render for FallbackMenuOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div();
        if let Some(active) = self.active.as_ref() {
            // Aspen fork: a press outside the menu closes it alone, as beside any other.
            root = root
                .child(gpui_base::shield(window, cx))
                .child(PopupMenu::claims_back(&active.menu))
                .child(
                    deferred(
                        anchored()
                            .position(active.position)
                            .snap_to_window_with_margin(px(8.))
                            .child(active.menu.clone()),
                    )
                    .with_priority(gpui_base::POPUP_PRIORITY),
                );
        }
        root
    }
}

/// Show the fallback popup menu through [`crate::Root`]'s overlay.
#[allow(dead_code)] // Only called where the native menu falls back (e.g. Linux).
pub(super) fn show(
    menu: NativeMenu,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let action_context = window.focused(cx);
    let Some(overlay) = WindowState::native_menu_overlay(window, cx) else {
        return;
    };
    overlay.update(cx, |overlay, cx| {
        overlay.show(menu, position, action_context, window, cx);
    });
}
