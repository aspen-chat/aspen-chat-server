//! Reading the app's accessibility tree as VoiceOver on macOS does: through the NSAccessibility
//! objects AccessKit's macOS adapter makes, the adapter GPUI's macOS windows hand their tree to.
//! The headless window hands its tree to an adapter made here on a view of its own, never put in a
//! window or shown (`Window::attach_a11y_adapter`), and [`Reader`] asks that view's objects what
//! the system's accessibility server asks them on a screen reader's behalf, in this process.

use gpui_kit::*;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, Sel};
use objc2::{class, msg_send, sel};
use objc2_foundation::{NSArray, NSNumber, NSString};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::rc::Rc;

/// The roles AppKit names (`NSAccessibilityRole`), with `AXHeading`, which WebKit and Chromium
/// give headings and VoiceOver moves between; a node said to be anything else is one VoiceOver
/// cannot tell the kind of.
const ROLES: &[&str] = &[
    "AXApplication",
    "AXBrowser",
    "AXBusyIndicator",
    "AXButton",
    "AXCell",
    "AXCheckBox",
    "AXColorWell",
    "AXColumn",
    "AXComboBox",
    "AXDateField",
    "AXDisclosureTriangle",
    "AXDrawer",
    "AXGrid",
    "AXGroup",
    "AXGrowArea",
    "AXHandle",
    "AXHeading",
    "AXHelpTag",
    "AXImage",
    "AXIncrementor",
    "AXLayoutArea",
    "AXLayoutItem",
    "AXLevelIndicator",
    "AXLink",
    "AXList",
    "AXMatte",
    "AXMenu",
    "AXMenuBar",
    "AXMenuBarItem",
    "AXMenuButton",
    "AXMenuItem",
    "AXOutline",
    "AXPage",
    "AXPopUpButton",
    "AXPopover",
    "AXProgressIndicator",
    "AXRadioButton",
    "AXRadioGroup",
    "AXRelevanceIndicator",
    "AXRow",
    "AXRuler",
    "AXRulerMarker",
    "AXScrollArea",
    "AXScrollBar",
    "AXSheet",
    "AXSlider",
    "AXSortButton",
    "AXSplitGroup",
    "AXSplitter",
    "AXStaticText",
    "AXSystemWide",
    "AXTabGroup",
    "AXTable",
    "AXTextArea",
    "AXTextField",
    "AXTimeField",
    "AXToolbar",
    "AXValueIndicator",
    "AXWindow",
];

/// Roles a person operates, which must be named.
const CONTROLS: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXComboBox",
    "AXDisclosureTriangle",
    "AXIncrementor",
    "AXLink",
    "AXMenuButton",
    "AXMenuItem",
    "AXPopUpButton",
    "AXRadioButton",
    "AXSlider",
    "AXTextArea",
    "AXTextField",
];

/// Those of them pressed, which offer a press unless disabled, and only then.
const PRESSED: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXDisclosureTriangle",
    "AXLink",
    "AXMenuButton",
    "AXMenuItem",
    "AXPopUpButton",
    "AXRadioButton",
];

/// Those of them the keyboard reaches each by its own focus, as it does not a menu's items, which
/// the menu has the focus for, nor a tab list's tabs, which the list has.
const FOCUSED: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXLink",
    "AXMenuButton",
    "AXPopUpButton",
];

/// The landmarks that must be named to be told apart (ARIA's region, and those axe asks names of
/// when there are several), by the subrole AppKit gives them.
const NAMED_LANDMARKS: &[&str] = &[
    "AXLandmarkComplementary",
    "AXLandmarkForm",
    "AXLandmarkNavigation",
    "AXLandmarkRegion",
    "AXLandmarkSearch",
];

/// The app's tree as the view's accessibility objects answer it.
pub struct Reader {
    view: Retained<AnyObject>,
}

/// Hands `window`'s accessibility to AccessKit's macOS adapter on a view made for it, as GPUI's
/// macOS windows do their own on their content view, the view having the keyboard, and waits for
/// a frame's tree to reach it. Answers the reader of that view, which asking for its children turns
/// the adapter on, as a screen reader's first question does.
pub fn attach(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> Reader {
    // SAFETY: AppKit is linked, and this is the main thread, which views are made on.
    let view: Retained<AnyObject> = unsafe { msg_send![class!(NSView), new] };
    let delivered = Rc::new(Cell::new(false));
    let attached = cx
        .update_window(window, |_, window, _| {
            let delivered = delivered.clone();
            let view = Retained::as_ptr(&view) as *mut c_void;
            window.attach_a11y_adapter(|callbacks| {
                // SAFETY: `view` is a live NSView, kept by the reader for as long as the adapter
                // is used, and this is the main thread.
                let mut adapter = unsafe {
                    accesskit_macos::SubclassingAdapter::new(
                        view,
                        Activation(callbacks.activation),
                        Actions(callbacks.action),
                    )
                };
                if let Some(events) = adapter.update_view_focus_state(true) {
                    events.raise();
                }
                Box::new(move |update| {
                    let events = adapter.update_if_active(|| {
                        delivered.set(true);
                        update
                    });
                    if let Some(events) = events {
                        events.raise();
                    }
                })
            })
        })
        .unwrap();
    assert!(attached, "the window takes an adapter");
    let reader = Reader { view };
    // The adapter has only the window's root until a frame drawn after it turns on sends it the
    // rest, so what is waited on is a frame's tree reaching it, each turn drawing another.
    reader.dump();
    crate::support::drive::settle_on(cx, window, "the adapter's first tree", |window| {
        window.refresh();
        delivered.get()
    });
    reader
}

impl Reader {
    /// The tree beneath the view, each node as [`read`] gives it.
    pub fn dump(&self) -> Value {
        autoreleasepool(|_| {
            let children = children(&self.view)
                .iter()
                .map(|child| read(child))
                .collect();
            json!({ "role": "view", "children": Value::Array(children) })
        })
    }

    /// The node the view says has focus, without its children, `None` when it names none.
    pub fn focused(&self) -> Option<Value> {
        autoreleasepool(|_| {
            // SAFETY: the view is live; AccessKit's subclass answers this on the main thread.
            let focus: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*self.view, accessibilityFocusedUIElement] };
            let focus = focus?;
            Some(Value::Object(read_one(&focus)))
        })
    }
}

/// `node`'s accessibility, and its children's: its role, subrole, title (what AccessKit says its
/// label is), help (its description), placeholder, value, identifier, whether it is enabled and
/// focused, whether it offers a press and to be focused, and its children.
fn read(node: &AnyObject) -> Value {
    let mut fields = read_one(node);
    let children = children(node).iter().map(|child| read(child)).collect();
    fields.insert("children".to_owned(), Value::Array(children));
    Value::Object(fields)
}

fn read_one(node: &AnyObject) -> Map<String, Value> {
    let said = |said: Option<Retained<NSString>>| {
        said.map_or(Value::Null, |said| Value::String(said.to_string()))
    };
    // SAFETY: each is a method of NSAccessibility AccessKit's objects answer, on the main thread:
    // the texts an `NSString` or nil, the value an `NSString`, an `NSNumber`, or nil, the flags a
    // `BOOL`.
    let (role, subrole, title, help, placeholder, identifier) = unsafe {
        (
            said(msg_send![node, accessibilityRole]),
            said(msg_send![node, accessibilitySubrole]),
            said(msg_send![node, accessibilityTitle]),
            said(msg_send![node, accessibilityHelp]),
            said(msg_send![node, accessibilityPlaceholderValue]),
            said(msg_send![node, accessibilityIdentifier]),
        )
    };
    let value: Option<Retained<AnyObject>> = unsafe { msg_send![node, accessibilityValue] };
    let enabled: bool = unsafe { msg_send![node, isAccessibilityEnabled] };
    let focused: bool = unsafe { msg_send![node, isAccessibilityFocused] };
    let value = match value {
        None => Value::Null,
        Some(value) => {
            if let Some(said) = value.downcast_ref::<NSString>() {
                Value::String(said.to_string())
            } else if let Some(number) = value.downcast_ref::<NSNumber>() {
                json!(number.as_f64())
            } else {
                Value::String(format!("<{}>", value.class().name().to_string_lossy()))
            }
        }
    };
    let allowed = |selector: Sel| -> bool {
        // SAFETY: AccessKit's objects answer which of their selectors a reader may use.
        unsafe { msg_send![node, isAccessibilitySelectorAllowed: selector] }
    };
    // A heading's level, as VoiceOver reads it on macOS 26 and later (`AXHeadingLevel`, which
    // AppKit's informal protocol answers through `accessibilityAttributeValue:`).
    let level = if role.as_str() == Some("AXHeading") && allowed(sel!(accessibilityAttributeValue:))
    {
        let attribute = NSString::from_str("AXHeadingLevel");
        // SAFETY: answers an `NSNumber`, an `NSString`, or nil for the attribute named, on the
        // main thread.
        let level: Option<Retained<AnyObject>> =
            unsafe { msg_send![node, accessibilityAttributeValue: &*attribute] };
        level
            .as_deref()
            .and_then(|level| level.downcast_ref::<NSNumber>())
            .map_or(Value::Null, |level| json!(level.as_isize()))
    } else {
        Value::Null
    };
    let mut fields = Map::new();
    for (field, value) in [
        ("role", role),
        ("subrole", subrole),
        ("title", title),
        ("help", help),
        ("placeholder", placeholder),
        ("value", value),
        ("level", level),
        ("identifier", identifier),
        ("enabled", Value::Bool(enabled)),
        ("focused", Value::Bool(focused)),
        (
            "pressable",
            Value::Bool(allowed(sel!(accessibilityPerformPress))),
        ),
        (
            "focusable",
            Value::Bool(allowed(sel!(setAccessibilityFocused:))),
        ),
    ] {
        fields.insert(field.to_owned(), value);
    }
    fields
}

fn children(node: &AnyObject) -> Vec<Retained<AnyObject>> {
    // SAFETY: answers an `NSArray` of accessibility objects or nil, on the main thread.
    let children: Option<Retained<NSArray<AnyObject>>> =
        unsafe { msg_send![node, accessibilityChildren] };
    children.map_or_else(Vec::new, |children| children.to_vec())
}

/// Every node of `tree` with its ancestors, outermost first.
fn walk(tree: &Value) -> Vec<(&Value, Vec<&Value>)> {
    fn visit<'a>(
        node: &'a Value,
        ancestors: &mut Vec<&'a Value>,
        all: &mut Vec<(&'a Value, Vec<&'a Value>)>,
    ) {
        all.push((node, ancestors.clone()));
        ancestors.push(node);
        for child in node["children"].as_array().into_iter().flatten() {
            visit(child, ancestors, all);
        }
        ancestors.pop();
    }
    let mut all = Vec::new();
    visit(tree, &mut Vec::new(), &mut all);
    all
}

fn text<'a>(node: &'a Value, field: &str) -> &'a str {
    node[field].as_str().unwrap_or_default().trim()
}

fn role(node: &Value) -> &str {
    text(node, "role")
}

/// Where `node` is: the named nodes it lies in, and it.
fn place(node: &Value, ancestors: &[&Value]) -> String {
    let path = ancestors
        .iter()
        .filter(|ancestor| !text(ancestor, "title").is_empty())
        .map(|ancestor| format!("{} {:?}", role(ancestor), text(ancestor, "title")));
    path.chain(std::iter::once(format!(
        "{} {:?}",
        role(node),
        text(node, "title")
    )))
    .collect::<Vec<_>>()
    .join(" > ")
}

/// Every violation of the rules in `tree`, as [`Reader::dump`] gives it, each a "rule: where: what"
/// line. The rules are axe's and those of Xcode's Accessibility Inspector, as far as
/// NSAccessibility tells them apart. `expect` may say `no_main` (a screen with no main landmark,
/// as a dialog over an empty page is), and `named`, nodes the tree must have, each by its `role`,
/// `subrole`, and `title`.
pub fn audit(tree: &Value, expect: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let mut problem = |rule: &str, node: &Value, ancestors: &[&Value], what: &str| {
        problems.push(format!("{rule}: {}: {what}", place(node, ancestors)));
    };
    let mut mains = 0;
    let mut landmarks: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    for (node, ancestors) in walk(tree).into_iter().skip(1) {
        let role = role(node);
        let subrole = text(node, "subrole");
        let named = !text(node, "title").is_empty()
            || !text(node, "help").is_empty()
            || (matches!(role, "AXTextField" | "AXTextArea" | "AXComboBox")
                && !text(node, "placeholder").is_empty());
        let enabled = node["enabled"] == true;
        let pressable = node["pressable"] == true;
        if !ROLES.contains(&role) {
            problem(
                "role",
                node,
                &ancestors,
                &format!("said to be {role:?}, a role VoiceOver does not know"),
            );
        }
        if CONTROLS.contains(&role) && !named {
            problem(
                "name",
                node,
                &ancestors,
                "a control with no accessible name",
            );
        }
        if PRESSED.contains(&role) && enabled && !pressable {
            problem("action", node, &ancestors, "a control that offers no press");
        }
        if PRESSED.contains(&role) && !enabled && pressable {
            problem(
                "disabled",
                node,
                &ancestors,
                "a disabled control that offers a press",
            );
        }
        let in_tab_list = ancestors
            .last()
            .is_some_and(|parent| self::role(parent) == "AXTabGroup");
        if FOCUSED.contains(&role) && pressable && !in_tab_list && node["focusable"] != true {
            problem(
                "keyboard",
                node,
                &ancestors,
                "a control that can be pressed and not focused",
            );
        }
        if role == "AXImage" && !named {
            problem(
                "image-alt",
                node,
                &ancestors,
                "an image neither named nor left out",
            );
        }
        if role == "AXHeading" && text(node, "title").is_empty() {
            problem("empty-heading", node, &ancestors, "a heading with no text");
        }
        // VoiceOver says a heading's level from `AXHeadingLevel`, and before macOS 26 from its
        // value, as WebKit and Chromium give both.
        if role == "AXHeading"
            && !(node["level"]
                .as_u64()
                .is_some_and(|level| (1..=6).contains(&level))
                && node["value"].as_f64() == node["level"].as_u64().map(|level| level as f64))
        {
            problem(
                "heading-level",
                node,
                &ancestors,
                &format!(
                    "a heading of level {} and value {}, not one level from 1 to 6",
                    node["level"], node["value"]
                ),
            );
        }
        if subrole == "AXDialog" && !named {
            problem("dialog-name", node, &ancestors, "a dialog with no name");
        }
        if subrole == "AXLandmarkMain" {
            mains += 1;
        }
        if NAMED_LANDMARKS.contains(&subrole) {
            if text(node, "title").is_empty() {
                problem(
                    "landmark-name",
                    node,
                    &ancestors,
                    &format!("a {subrole} with no name"),
                );
            }
            *landmarks
                .entry((subrole.to_owned(), text(node, "title").to_owned()))
                .or_default() += 1;
        }
        if let Some(id) = node["identifier"].as_str() {
            *ids.entry(id.to_owned()).or_default() += 1;
        }
    }
    if mains != 1 && expect["no_main"] != true {
        problems.push(format!(
            "landmark-one-main: {mains} main landmarks, not one"
        ));
    }
    for ((kind, name), count) in landmarks {
        if count > 1 {
            problems.push(format!(
                "landmark-unique: {count} {kind} landmarks named {name:?}"
            ));
        }
    }
    for (id, count) in ids {
        if count > 1 {
            problems.push(format!("duplicate-id: {count} nodes with the id {id:?}"));
        }
    }
    for check in expect["named"].as_array().into_iter().flatten() {
        let found = walk(tree).into_iter().any(|(node, _)| {
            ["role", "subrole", "title"]
                .iter()
                .all(|field| check[*field].is_null() || check[*field] == node[*field])
        });
        if !found {
            problems.push(format!("expected: no {check} in the tree"));
        }
    }
    problems
}

struct Activation(Box<dyn Fn() -> Option<accesskit::TreeUpdate> + Send>);

impl accesskit::ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        (self.0)()
    }
}

struct Actions(Box<dyn Fn(accesskit::ActionRequest) + Send>);

impl accesskit::ActionHandler for Actions {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        (self.0)(request)
    }
}
