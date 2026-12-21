//! What assistive technology is told of each control of the kit that can be disabled: that it is,
//! and nothing to do to it, or that it is not, and what to do; and of a button shown loading, that
//! it is busy.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::Tab;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, TestAppContext, Window, div, px,
};

/// Makes one control, disabled or not.
type Make = fn(bool, &mut Window, &mut App) -> AnyElement;

/// Each control, by name, and how many nodes of it a person operates.
const CONTROLS: &[(&str, usize, Make)] = &[
    ("button", 1, |disabled, _, _| {
        Button::new("button")
            .label("Press")
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("link button", 1, |disabled, _, _| {
        Button::new("link-button")
            .link()
            .label("Press")
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("menu button", 1, |disabled, _, _| {
        let button = Button::new("menu-button").label("Menu").disabled(disabled);
        #[expect(
            clippy::disallowed_methods,
            reason = "the menu, whose name this does without, never opens"
        )]
        let menu = button.dropdown_menu(|menu, _, _| menu);
        menu.into_any_element()
    }),
    ("check box", 1, |disabled, _, _| {
        Checkbox::new("check-box")
            .label("Tick")
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("radio button", 1, |disabled, _, _| {
        Radio::new("radio")
            .label("One")
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("radio group", 2, |disabled, _, _| {
        RadioGroup::horizontal("radio-group")
            .child(Radio::new("one").label("One"))
            .child(Radio::new("two").label("Two"))
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("switch", 1, |disabled, _, _| {
        Switch::new("switch")
            .label("Turn")
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("tab", 1, |disabled, _, _| {
        Tab::new()
            .label("Tab")
            .disabled(disabled)
            .on_click(|_, _, _| {})
            .into_any_element()
    }),
    ("slider", 1, |disabled, window, cx| {
        let state = window.use_keyed_state("slider", cx, |_, _| SliderState::new());
        Slider::new(&state).disabled(disabled).into_any_element()
    }),
    ("input", 1, |disabled, window, cx| {
        let state = window.use_keyed_state("input", cx, InputState::new);
        Input::new(&state).disabled(disabled).into_any_element()
    }),
    ("textarea", 1, |disabled, window, cx| {
        let state = window.use_keyed_state("textarea", cx, TextareaState::new);
        Textarea::new(&state).disabled(disabled).into_any_element()
    }),
    ("menu items", 2, |disabled, window, cx| {
        let menu = window.use_keyed_state("menu", cx, |window, cx| {
            PopupMenu::build(window, cx, |menu, window, cx| {
                let sub = PopupMenu::build(window, cx, |menu, _, _| menu);
                let item = PopupMenuItem::new("Item").on_click(|_, _, _| {});
                menu.item(item.disabled(disabled))
                    .item(PopupMenuItem::submenu("More", sub).disabled(disabled))
            })
        });
        let menu = menu.read(cx).clone();
        div().child(menu).into_any_element()
    }),
];

struct Shown {
    make: Make,
    disabled: bool,
}

impl Render for Shown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("shown")
            .size(px(300.))
            .child((self.make)(self.disabled, window, cx))
    }
}

/// The nodes a person operates: those of a control's role.
fn operated(tree: &serde_json::Value) -> Vec<serde_json::Value> {
    const ROLES: &[&str] = &[
        "Button",
        "Link",
        "CheckBox",
        "RadioButton",
        "Switch",
        "Tab",
        "Slider",
        "TextInput",
        "MultilineTextInput",
        "MenuItem",
    ];
    let nodes = tree["nodes"].as_object().expect("the tree has nodes");
    nodes
        .values()
        .map(|node| node["aria"].clone())
        .filter(|aria| ROLES.contains(&aria["role"].as_str().unwrap_or_default()))
        .collect()
}

/// What a person could do to a control by its node, beside reaching it.
fn offered(aria: &serde_json::Value) -> Vec<&str> {
    let actions = aria["on_action"].as_array();
    let actions = actions.into_iter().flatten().filter_map(|it| it.as_str());
    actions
        .filter(|action| !matches!(*action, "Focus" | "Blur" | "ScrollIntoView"))
        .collect()
}

/// The accessibility tree of the control `make` makes.
fn told(make: Make, disabled: bool, cx: &mut TestAppContext) -> serde_json::Value {
    let (_, cx) = cx.add_window_view(|_, _| Shown { make, disabled });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_accessibility_activation();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let tree = cx.update(|window, _| window.debug_a11y_tree_json());
    serde_json::from_str(&tree.expect("an accessibility tree")).unwrap()
}

#[gpui_kit::test]
fn a_disabled_control_says_so_and_offers_nothing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::component::init);
    let mut wrong = Vec::new();
    for (name, count, make) in CONTROLS {
        for disabled in [false, true] {
            let tree = told(*make, disabled, cx);
            let found = operated(&tree);
            assert_eq!(found.len(), *count, "{name}: {tree:#}");
            for aria in &found {
                let says = aria["disabled"] == true;
                let offers = !offered(aria).is_empty();
                if says != disabled || offers == disabled {
                    wrong.push(format!("{name}, disabled {disabled}: {aria}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[gpui_kit::test]
fn a_loading_button_says_it_is_busy(cx: &mut TestAppContext) {
    cx.update(gpui_kit::component::init);
    let made: [(bool, Make); 2] = [
        (false, |_, _, _| {
            Button::new("button").label("Press").into_any_element()
        }),
        (true, |_, _, _| {
            let button = Button::new("button").label("Press");
            button.loading(true).into_any_element()
        }),
    ];
    for (loading, make) in made {
        let found = operated(&told(make, false, cx));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["busy"] == true, loading, "{}", found[0]);
    }
}
