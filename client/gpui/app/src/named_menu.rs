//! Menus as assistive technology meets them. A menu is named by the control that opens it, as
//! the web client's are by their trigger (`aria-labelledby`), so a screen reader says which menu
//! opened; and the Menu key opens a focused thing's menu wherever Shift+F10 does.
//!
//! gpui-kit's own `dropdown_menu` and `context_menu` leave the menu unnamed, so this crate's
//! `clippy.toml` refuses them outside this module: every menu is built through
//! [`NamedDropdownMenu`], [`NamedContextMenu`], or [`NamedHeldMenu`], which take its name.
//!
//! [`dropdown`] is the button a choice among several is made from, whose menu lists them.

use crate::hold;
use crate::icons::Icon;
use crate::theme::ActiveTokens as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::h_flex;
use gpui_kit::component::menu::{
    ContextMenu, ContextMenuExt, DropdownMenu, PopupMenu, ShowContextMenu,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// The button of a closed dropdown (`selectButtonClass`), its menu given by
/// [`NamedDropdownMenu::named_menu`]: as wide as what it is in, `shown`, the choice made, at its
/// start, and a caret at its end. A screen reader hears `label`, what is chosen here, and then
/// `shown`.
pub fn dropdown(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    shown: impl Into<SharedString>,
) -> Button {
    let shown = shown.into();
    Button::new(id)
        .outline()
        .w_full()
        .accessibility_label(label)
        .accessibility_description(shown.clone())
        .child(DropdownFace { shown })
}

/// What a [`dropdown`]'s button shows.
#[derive(IntoElement)]
struct DropdownFace {
    shown: SharedString,
}

impl RenderOnce for DropdownFace {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .justify_between()
            .gap_2()
            .child(div().min_w_0().truncate().child(self.shown))
            .child(Icon::CaretDown.sized(14.).text_color(cx.tokens().ink_muted))
    }
}

/// Builds a menu's items, as gpui-kit's menus take them.
type Build = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// Told whether a menu is now open.
type OnOpenChange = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// `build`, with the menu it builds named `name`.
fn named(
    name: SharedString,
    build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| build(menu.accessibility_label(name.clone()), window, cx)
}

/// A control that opens a menu when pressed.
pub trait NamedDropdownMenu: DropdownMenu {
    /// Opens the menu `build` makes below the control's start when it is pressed, named `name`,
    /// which is the control's own label (what a screen reader read on reaching it).
    fn named_menu(
        self,
        name: impl Into<SharedString>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> NamedDropdown<Self> {
        NamedDropdown {
            trigger: self,
            anchor: Anchor::TopLeft,
            beside_panes: false,
            build: Rc::new(named(name.into(), build)),
            on_open_change: None,
        }
    }
}

impl<T: DropdownMenu> NamedDropdownMenu for T {}

/// An element with a menu opened by a right click, Shift+F10, or the Menu key.
pub trait NamedContextMenu: ContextMenuExt + Sized {
    /// Opens the menu `build` makes, named `name`: what the element is, as its menu is of it
    /// ("Message from Ada", "#general").
    #[track_caller]
    fn named_context_menu(
        self,
        name: impl Into<SharedString>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> ContextMenu<Self> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a context menu is made, named"
        )]
        let menu = self.context_menu(named(name.into(), build));
        menu
    }
}

impl<T: ContextMenuExt> NamedContextMenu for T {}

/// An element with a context menu, and another for a finger held on it.
pub trait NamedHeldMenu: Sized {
    /// Opens the menu `build` makes beneath the element, or above it without room beneath, when a
    /// finger is held on it, named `name`, a press felt in the hand. Nothing around the element
    /// hears of the press.
    fn named_held_menu(
        self,
        name: impl Into<SharedString>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self;
}

impl<E: ParentElement + Styled> NamedHeldMenu for ContextMenu<E> {
    fn named_held_menu(
        self,
        name: impl Into<SharedString>,
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        let build = named(name.into(), build);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a held menu is made, named"
        )]
        let menu = self.held_menu(move |menu, window, cx| {
            // Built once, as the press takes.
            hold::feel_press(cx);
            build(menu, window, cx)
        });
        menu
    }
}

/// A control with the menu [`NamedDropdownMenu::named_menu`] gave it.
#[derive(IntoElement)]
pub struct NamedDropdown<T: DropdownMenu> {
    trigger: T,
    anchor: Anchor,
    /// Where more than one pane shows, the menu opens beside the control instead of at `anchor`.
    beside_panes: bool,
    build: Build,
    on_open_change: Option<OnOpenChange>,
}

impl<T: DropdownMenu> NamedDropdown<T> {
    /// Which of the control's corners the menu opens at; its top left unless set.
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// Opens the menu beside the control, their tops level ("end top"), where there is room for it
    /// and its submenus: wherever more than one pane shows (`layout::medium_window`). A row on one
    /// pane spans the screen, so there the menu opens at its anchor.
    pub fn beside_panes(mut self) -> Self {
        self.beside_panes = true;
        self
    }

    /// Called with the menu's new state each time it opens or closes.
    pub fn on_open_change(
        mut self,
        changed: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(changed));
        self
    }
}

impl<T: DropdownMenu> RenderOnce for NamedDropdown<T> {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let build = self.build;
        let beside = self.beside_panes && crate::layout::medium_window(window);
        #[expect(
            clippy::disallowed_methods,
            reason = "the one place a dropdown menu is made, named"
        )]
        let popover = self
            .trigger
            .dropdown_menu_with_anchor(self.anchor, move |menu, window, cx| build(menu, window, cx))
            .when(beside, |popover| popover.beside());
        match self.on_open_change {
            Some(changed) => popover
                .on_open_change(move |open, window, cx| changed(open, window, cx))
                .into_any_element(),
            None => popover.into_any_element(),
        }
    }
}

/// Binds the Menu key to what Shift+F10 does (gpui-kit binds that one): opening the menu of
/// whatever holds focus. Bound once for the app, however many windows it opens.
pub fn bind_menu_key(cx: &mut App) {
    struct Bound;
    impl Global for Bound {}
    if cx.has_global::<Bound>() {
        return;
    }
    cx.set_global(Bound);
    cx.bind_keys([KeyBinding::new("menu", ShowContextMenu, None)]);
}
