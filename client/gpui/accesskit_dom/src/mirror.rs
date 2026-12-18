//! The elements an AccessKit tree is kept as.

use crate::describe::{self, Conduit, Described, Tag, describe, element_id};
use accesskit::{Action, ActionData, ActionRequest, NodeId, TreeId, TreeUpdate};
use accesskit_consumer::{Node, Tree, TreeChangeHandler};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

/// How long an element a screen reader moved to keeps the document's focus while the app has not
/// taken it: longer than an app takes to answer, and short enough that one which refuses it is
/// found where its focus is.
const TAKING_FOCUS_MS: f64 = 500.;

/// Elements stand where their nodes are drawn, so a screen reader's highlight and its presses land
/// there, and are never seen nor pressed themselves: the canvas under them draws, and takes the
/// pointer. `clip` rather than `hidden`, which a browser would still scroll within to bring an
/// element into view, moving every element off what it stands for. Words keep their spaces, and
/// those of a paragraph follow one another in the line, where a screen reader reads them as one.
/// Android's Chrome zooms onto a focused field whose font is smaller than 16px.
const STYLE: &str = "\
[data-accesskit]{position:fixed;left:0;top:0;width:100%;height:100%;overflow:hidden;\
overflow:clip;contain:strict;opacity:0;pointer-events:none;outline:none;\
-webkit-user-select:none;user-select:none}\
[data-accesskit] *{position:absolute;box-sizing:border-box;margin:0;padding:0;border:0;\
min-width:1px;min-height:1px;overflow:hidden;overflow:clip;outline:none;white-space:pre-wrap;\
overflow-wrap:anywhere}\
[data-accesskit] .line{position:static;display:inline}\
[data-accesskit] :is(input,textarea){resize:none;overflow:hidden;font:16px sans-serif;-webkit-user-select:text;user-select:text}";

/// Where the document's focus belongs, for a screen reader to find it where the app's is and for
/// the keyboard to reach the app.
pub enum Receiver {
    /// Where it is: what a screen reader moved to, which the app was asked to focus and has not
    /// answered about.
    AsIs,
    /// The field the keyboard types into.
    Conduit,
    /// The focused node's element.
    Element(web_sys::HtmlElement),
    /// The container of them all, with nothing focused that has an element.
    Page,
}

/// What a screen reader asks of the app, through the elements.
pub trait Host {
    /// Asks the app to act on a node.
    fn act(&self, request: ActionRequest);
    /// A screen reader moved to a text field that types through a field of this kind, which is to
    /// take the document's focus at once: it is already described as that field, and a touch
    /// keyboard opens only for what is focused within the press.
    fn type_into(&self, kind: Conduit);
}

/// An accessibility tree kept as elements in `container`.
pub struct Mirror {
    state: Rc<RefCell<State>>,
    container: web_sys::HtmlElement,
    listeners: Vec<(&'static str, Listener)>,
}

/// `Fn`, not `FnMut`, which JavaScript may not call again while it runs: a focus moved as another is
/// heard is heard within it.
type Listener = Closure<dyn Fn(web_sys::Event)>;

struct State {
    document: web_sys::Document,
    tree: Tree,
    kept: HashMap<NodeId, Kept>,
    /// How many CSS pixels one of the tree's is.
    scale: f64,
    /// The focused text field the conduit stands for, whose own element is then only the conduit's
    /// place.
    typed: Option<NodeId>,
    conduit: Option<StandIn>,
    /// The node a screen reader moved to and the app was asked to focus, and until when it is
    /// waited for.
    asked: Option<(NodeId, f64)>,
}

/// The conduit standing for a focused text field.
struct StandIn {
    node: NodeId,
    element: web_sys::HtmlElement,
    kind: Conduit,
    /// What was last said of it, and where it was last put.
    attributes: Vec<(&'static str, String)>,
    place: Option<Place>,
}

/// An element, and what was last written to it.
struct Kept {
    element: web_sys::HtmlElement,
    kind: Kind,
    attributes: Vec<(&'static str, String)>,
    text: Option<web_sys::Text>,
    words: String,
    value: Option<String>,
    place: Option<Place>,
    children: Vec<NodeId>,
}

/// What a node's element is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Node(Tag),
    /// A place for the conduit, which stands for the node, in the order it is read in.
    Owner,
}

/// Where an element stands, in CSS pixels from the element it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    InLine,
    At {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
}

#[derive(Default)]
struct Changes {
    added: Vec<NodeId>,
    updated: Vec<NodeId>,
    removed: Vec<NodeId>,
}

impl TreeChangeHandler for Changes {
    fn node_added(&mut self, node: &Node) {
        self.added.push(node.locate().0);
    }

    fn node_updated(&mut self, old: &Node, new: &Node) {
        self.updated.push(new.locate().0);
        let origin = |node: &Node| node.raw_bounds().map(|bounds| bounds.origin());
        if origin(old) != origin(new) {
            // What is in it is placed from it.
            self.updated
                .extend(new.children().map(|child| child.locate().0));
        }
    }

    fn focus_moved(&mut self, _: Option<&Node>, _: Option<&Node>) {}

    fn node_removed(&mut self, node: &Node) {
        self.removed.push(node.locate().0);
    }
}

impl Mirror {
    /// Keeps `tree`, the whole of one, in `container`, an element of its own in the document.
    pub fn new(
        container: web_sys::HtmlElement,
        tree: TreeUpdate,
        host: Rc<dyn Host>,
    ) -> Result<Self, JsValue> {
        let document = container.owner_document().ok_or("no document")?;
        container.set_attribute("data-accesskit", "")?;
        // What is focused when nothing in the app is: keys reach the app from it, and a screen
        // reader finds no field there to start typing into.
        container.set_tab_index(-1);
        let style = document.create_element("style")?;
        style.set_text_content(Some(STYLE));
        container.prepend_with_node_1(&style)?;

        let tree = Tree::new(tree, true);
        let nodes: Vec<_> = std::iter::once(tree.state().root())
            .flat_map(descendants)
            .map(|node| node.locate().0)
            .collect();
        let root = tree.state().root().locate().0;
        let mut state = State {
            document,
            tree,
            kept: HashMap::new(),
            scale: 1.,
            typed: None,
            conduit: None,
            asked: None,
        };
        state.keep(&nodes, &[]);
        // Before the conduit, which then is reached where it stands for a field.
        style.after_with_node_1(&state.kept[&root].element)?;

        let mut mirror = Self {
            state: Rc::new(RefCell::new(state)),
            container,
            listeners: Vec::new(),
        };
        mirror.listen("click", clicked, &host);
        mirror.listen("focusin", focused, &host);
        mirror.listen("input", set, &host);
        Ok(mirror)
    }

    /// Follows the tree as it changes: only what differs from the last is written. While a text
    /// field is focused the conduit stands for it, and the answer is the kind of field to give
    /// [`Self::stand_in`].
    pub fn update(&self, update: TreeUpdate) -> Option<Conduit> {
        let mut state = self.state.borrow_mut();
        let mut changes = Changes::default();
        state.tree.update_and_process_changes(update, &mut changes);
        for id in &changes.removed {
            if let Some(kept) = state.kept.remove(id) {
                kept.element.remove();
            }
        }
        let focus = state.focus();
        if state.asked.is_some_and(|(asked, _)| asked == focus) {
            state.asked = None;
        }
        // Until the app takes the focus it was asked to, the conduit goes on standing for what it
        // was asked to focus.
        let kind = if state.asked().is_some() {
            state.conduit.as_ref().map(|conduit| conduit.kind)
        } else {
            let kind = state
                .node(focus)
                .and_then(|node| describe::conduit(node.role()));
            let typed = kind.map(|_| focus);
            if state.typed != typed {
                changes.updated.extend(state.typed);
                changes.updated.extend(typed);
                state.typed = typed;
            }
            if kind.is_none()
                && let Some(conduit) = state.conduit.take()
            {
                conduit.withdraw();
            }
            kind
        };
        changes.settle(&state);
        state.keep(&changes.added, &changes.updated);
        kind
    }

    /// Has `element` stand for the text field being typed into, described as it is and read where
    /// it stands. `placed` puts it where the field is drawn, for a screen reader's highlight and
    /// an input method's suggestions; not where showing it would move the page under a touch
    /// keyboard. Whether it stood for another, or none, before.
    pub fn stand_in(&self, kind: Conduit, element: &web_sys::HtmlElement, placed: bool) -> bool {
        self.state.borrow_mut().stand_in(kind, element, placed)
    }

    /// Follows the canvas: `scale` CSS pixels to each of the tree's, and the size it is shown at.
    pub fn resize(&self, scale: f64, width: f64, height: f64) {
        let style = self.container.style();
        style.set_property("width", &format!("{width}px")).ok();
        style.set_property("height", &format!("{height}px")).ok();
        let mut state = self.state.borrow_mut();
        if state.scale != scale {
            state.scale = scale;
            let nodes: Vec<_> = state.kept.keys().copied().collect();
            state.keep(&[], &nodes);
        }
    }

    /// Where the document's focus belongs now.
    pub fn receiver(&self) -> Receiver {
        let state = self.state.borrow();
        if state.asked().is_some() {
            return Receiver::AsIs;
        }
        if state.conduit.is_some() {
            return Receiver::Conduit;
        }
        let focus = state.focus();
        if focus == state.tree.state().root().locate().0 {
            return Receiver::Page;
        }
        match state.kept.get(&focus) {
            Some(kept) => Receiver::Element(kept.element.clone()),
            None => Receiver::Page,
        }
    }

    fn listen(
        &mut self,
        event: &'static str,
        heard: fn(&RefCell<State>, &web_sys::Event, &dyn Host),
        host: &Rc<dyn Host>,
    ) {
        let (state, host) = (Rc::downgrade(&self.state), host.clone());
        let closure: Listener = Closure::new(move |event: web_sys::Event| {
            if let Some(state) = state.upgrade() {
                heard(&state, &event, &*host);
            }
        });
        if let Err(error) = self
            .container
            .add_event_listener_with_callback(event, closure.as_ref().unchecked_ref())
        {
            log::error!("a screen reader's {event} will not be heard: {error:?}");
        }
        self.listeners.push((event, closure));
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        for (event, closure) in &self.listeners {
            self.container
                .remove_event_listener_with_callback(event, closure.as_ref().unchecked_ref())
                .ok();
        }
    }
}

/// A screen reader pressed an element. Nothing else does: the pointer passes through them all to
/// the canvas, and the keyboard's Enter presses no element of these.
fn clicked(state: &RefCell<State>, event: &web_sys::Event, host: &dyn Host) {
    let Some(target) = target(event) else {
        return;
    };
    let request = {
        let state = state.borrow();
        let Some(node) = state.node_of(&target) else {
            return;
        };
        // The browser's own answer to the press, a focus or a slider's jump, is the app's to give.
        event.prevent_default();
        // The innermost that can be pressed, as a press bubbles up a page.
        state
            .answering(node, Action::Click)
            .or_else(|| state.answering(node, Action::Focus))
    };
    if let Some(request) = request {
        host.act(request);
    }
}

/// An element took the document's focus: the app's, which was followed there, or a screen
/// reader's, which the app is asked to follow.
fn focused(state: &RefCell<State>, event: &web_sys::Event, host: &dyn Host) {
    let Some(target) = target(event) else {
        return;
    };
    let (request, types) = {
        let mut state = state.borrow_mut();
        let Some(id) = state.node_of(&target) else {
            return;
        };
        if id == state.focus() {
            return;
        }
        let Some(node) = state.node(id) else {
            return;
        };
        if !node.data().supports_action(Action::Focus) {
            return;
        }
        let types = describe::conduit(node.role()).filter(|_| !node.is_read_only_or_disabled());
        state.asked = Some((id, js_sys::Date::now() + TAKING_FOCUS_MS));
        (request(id, Action::Focus, None), types)
    };
    host.act(request);
    if let Some(kind) = types {
        host.type_into(kind);
    }
}

/// A screen reader set the value of a field or a slider.
fn set(state: &RefCell<State>, event: &web_sys::Event, host: &dyn Host) {
    let Some(target) = target(event) else {
        return;
    };
    let request = {
        let state = state.borrow();
        let Some(id) = state.node_of(&target) else {
            return;
        };
        let (Some(node), Some(kept)) = (state.node(id), state.kept.get(&id)) else {
            return;
        };
        let Some(value) = read_value(&kept.element, kept.kind) else {
            return;
        };
        // The app's value is what is shown, which it may hold to what it was.
        if let Some(held) = &kept.value {
            write_value(&kept.element, kept.kind, held);
        }
        let data = node.data();
        match data.numeric_value() {
            Some(held) => {
                let Ok(value) = value.parse::<f64>() else {
                    return;
                };
                let step = if value > held {
                    Action::Increment
                } else {
                    Action::Decrement
                };
                if value == held {
                    return;
                } else if data.supports_action(Action::SetValue) {
                    request(id, Action::SetValue, Some(ActionData::NumericValue(value)))
                } else if data.supports_action(step) {
                    request(id, step, None)
                } else {
                    return;
                }
            }
            None if data.supports_action(Action::SetValue) => {
                request(id, Action::SetValue, Some(ActionData::Value(value.into())))
            }
            None => return,
        }
    };
    host.act(request);
}

fn request(node: NodeId, action: Action, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: node,
        data,
    }
}

fn target(event: &web_sys::Event) -> Option<web_sys::Element> {
    event.target()?.dyn_into().ok()
}

fn descendants(node: Node<'_>) -> Vec<Node<'_>> {
    let mut found = vec![node];
    let mut at = 0;
    while let Some(node) = found.get(at).copied() {
        found.extend(node.children());
        at += 1;
    }
    found
}

impl Changes {
    /// Each node once, and only those there are.
    fn settle(&mut self, state: &State) {
        self.updated
            .retain(|id| state.kept.contains_key(id) && state.node(*id).is_some());
        self.updated.sort_unstable();
        self.updated.dedup();
    }
}

impl State {
    fn node(&self, id: NodeId) -> Option<Node<'_>> {
        self.tree.state().node_by_tree_local_id(id, TreeId::ROOT)
    }

    /// The node `element` is kept for.
    fn node_of(&self, element: &web_sys::Element) -> Option<NodeId> {
        let id = NodeId(element.id().strip_prefix("node-")?.parse().ok()?);
        self.kept.contains_key(&id).then_some(id)
    }

    /// The app's focus itself, not the part of it that is current.
    fn focus(&self) -> NodeId {
        let state = self.tree.state();
        state
            .locate_node(state.focus_id_in_tree())
            .map_or(state.root().locate().0, |(node, _)| node)
    }

    /// The node the app was asked to focus and may still take.
    fn asked(&self) -> Option<NodeId> {
        self.asked
            .filter(|(node, until)| js_sys::Date::now() < *until && self.kept.contains_key(node))
            .map(|(node, _)| node)
    }

    /// What asks `node`, or the nearest it is in that can, for `action`.
    fn answering(&self, node: NodeId, action: Action) -> Option<ActionRequest> {
        let mut at = self.node(node);
        while let Some(node) = at {
            if node.data().supports_action(action) {
                return Some(request(node.locate().0, action, None));
            }
            at = node.parent();
        }
        None
    }

    /// Writes what each node is now to its element, then what each holds. New elements are put
    /// together before they go into the document: a live region's are announced as they come, with
    /// the words they have then.
    fn keep(&mut self, added: &[NodeId], updated: &[NodeId]) {
        for &id in added.iter().chain(updated) {
            self.write(id);
        }
        let focused = self.focused_path();
        for &id in added.iter().chain(updated) {
            self.fill(id, &focused);
        }
    }

    /// Writes what the node `id` is to its element, made where there is none of its kind.
    fn write(&mut self, id: NodeId) {
        let owner = self.typed == Some(id);
        let Some(node) = self.tree.state().node_by_tree_local_id(id, TreeId::ROOT) else {
            return;
        };
        let place = place_of(&node, self.scale);
        let described = if owner {
            let conduit = self.conduit.as_ref().map(|conduit| conduit.element.id());
            Described {
                tag: Tag::Block,
                attributes: conduit
                    .map(|conduit| ("aria-owns", conduit.into()))
                    .into_iter()
                    .collect(),
                text: "".into(),
                value: None,
            }
        } else {
            describe(&node, None)
        };
        let kind = if owner {
            Kind::Owner
        } else {
            Kind::Node(described.tag)
        };
        let made = match self.kept.get(&id) {
            Some(kept) if kept.kind == kind => None,
            kept => {
                let Some(made) = make(&self.document, id, kind) else {
                    return;
                };
                if let Some(kept) = kept {
                    kept.element.replace_with_with_node_1(&made.element).ok();
                }
                Some(made)
            }
        };
        if let Some(made) = made {
            self.kept.insert(id, made);
        }
        let Some(kept) = self.kept.get_mut(&id) else {
            return;
        };
        write_attributes(&kept.element, &mut kept.attributes, &described.attributes);
        if kept.words != *described.text {
            match &kept.text {
                Some(text) => text.set_data(&described.text),
                None => {
                    let text = self.document.create_text_node(&described.text);
                    let first = kept.element.first_child();
                    kept.element.insert_before(&text, first.as_ref()).ok();
                    kept.text = Some(text);
                }
            }
            kept.words = described.text.into_owned();
        }
        if let Some(value) = described.value
            && kept.value.as_deref() != Some(&*value)
        {
            write_value(&kept.element, kept.kind, &value);
            kept.value = Some(value.into_owned());
        }
        if kept.place != Some(place) {
            put(&kept.element, place, kept.place);
            kept.place = Some(place);
        }
    }

    /// Puts the elements of what the node `id` holds in it, in order. An element already in its
    /// place is not touched, and the one the document's focus is in never is: moving it would take
    /// the focus from it.
    fn fill(&mut self, id: NodeId, focused: &[NodeId]) {
        let wanted: Vec<NodeId> = match self.tree.state().node_by_tree_local_id(id, TreeId::ROOT) {
            Some(node) if self.typed != Some(id) && describe::holds_elements(&node) => node
                .children()
                .filter(|child| describe::shape(child.role()) != describe::Shape::Run)
                .map(|child| child.locate().0)
                .collect(),
            _ => Vec::new(),
        };
        let Some(kept) = self.kept.get(&id) else {
            return;
        };
        if kept.children == wanted {
            return;
        }
        let parent = &kept.element;
        let same = |(a, b): &(&NodeId, &NodeId)| a == b;
        let before = kept.children.iter().zip(&wanted).take_while(same).count();
        let after = kept.children[before..]
            .iter()
            .rev()
            .zip(wanted[before..].iter().rev())
            .take_while(same)
            .count();
        let staying: HashSet<_> = wanted[before..wanted.len() - after].iter().collect();
        for gone in &kept.children[before..kept.children.len() - after] {
            if !staying.contains(gone)
                && let Some(gone) = self.kept.get(gone)
                && gone.element.parent_node().as_ref() == Some(parent.as_ref())
            {
                gone.element.remove();
            }
        }
        let element = |id: &NodeId| self.kept.get(id).map(|kept| &kept.element);
        let mut at = match before
            .checked_sub(1)
            .and_then(|last| element(&wanted[last]))
        {
            Some(last) => last.next_sibling(),
            None => match &kept.text {
                Some(text) => text.next_sibling(),
                None => parent.first_child(),
            },
        };
        for child in &wanted[before..wanted.len() - after] {
            let Some(child_element) = element(child) else {
                continue;
            };
            let node: &web_sys::Node = child_element;
            if focused.contains(child) && child_element.parent_node().as_ref() == Some(parent) {
                // What stands before it goes after it, and is put in order there.
                while let Some(between) = at.take_if(|at| *at != *node) {
                    at = between.next_sibling();
                    parent.append_child(&between).ok();
                }
            }
            if at.as_ref() == Some(node) {
                at = node.next_sibling();
            } else {
                parent.insert_before(node, at.as_ref()).ok();
            }
        }
        if let Some(kept) = self.kept.get_mut(&id) {
            kept.children = wanted;
        }
    }

    /// The node whose element holds the document's focus, and every one it is in.
    fn focused_path(&self) -> Vec<NodeId> {
        let mut path = Vec::new();
        let mut at = self
            .document
            .active_element()
            .and_then(|active| self.node_of(&active))
            .and_then(|id| self.node(id));
        while let Some(node) = at {
            path.push(node.locate().0);
            at = node.parent();
        }
        path
    }

    fn stand_in(&mut self, kind: Conduit, element: &web_sys::HtmlElement, placed: bool) -> bool {
        let id = self.asked().unwrap_or_else(|| self.focus());
        let Some(node) = self.tree.state().node_by_tree_local_id(id, TreeId::ROOT) else {
            return false;
        };
        let moved = self.conduit.as_ref().map(|conduit| conduit.node) != Some(id);
        let mut conduit = match self.conduit.take() {
            Some(conduit) if conduit.element == *element => StandIn {
                node: id,
                kind,
                ..conduit
            },
            other => {
                if let Some(other) = other {
                    other.withdraw();
                }
                StandIn {
                    node: id,
                    element: element.clone(),
                    kind,
                    attributes: Vec::new(),
                    place: None,
                }
            }
        };
        let mut described = describe(&node, Some(kind));
        // How it types is the platform's: what it is, and whether it can.
        described
            .attributes
            .retain(|(name, _)| !matches!(*name, "type" | "readonly"));
        // The list its current suggestion is in.
        if described.attribute("aria-controls").is_none()
            && let Some(list) = node.active_descendant().and_then(|part| part.parent())
        {
            let list = element_id(list.locate().0);
            described.attributes.push(("aria-controls", list.into()));
        }
        write_attributes(element, &mut conduit.attributes, &described.attributes);
        if placed && let Some(bounds) = node.raw_bounds() {
            let place = Place::At {
                x: round(bounds.x0 * self.scale),
                y: round(bounds.y0 * self.scale),
                width: round(bounds.width() * self.scale),
                height: round(bounds.height() * self.scale),
            };
            if conduit.place != Some(place) {
                put(element, place, conduit.place);
                conduit.place = Some(place);
            }
        }
        self.conduit = Some(conduit);
        if self.typed == Some(id) {
            self.write(id);
        }
        moved
    }
}

impl StandIn {
    /// Says nothing of the field any more: it stands for no node.
    fn withdraw(&self) {
        for (name, _) in &self.attributes {
            self.element.remove_attribute(name).ok();
        }
    }
}

fn make(document: &web_sys::Document, id: NodeId, kind: Kind) -> Option<Kept> {
    let name = match kind {
        Kind::Node(Tag::Block) | Kind::Owner => "div",
        Kind::Node(Tag::Input) => "input",
        Kind::Node(Tag::Lines) => "textarea",
    };
    let element: web_sys::HtmlElement = match document.create_element(name) {
        Ok(element) => element.unchecked_into(),
        Err(error) => {
            log::error!("a node of the accessibility tree has no element: {error:?}");
            return None;
        }
    };
    element.set_id(&element_id(id));
    Some(Kept {
        element,
        kind,
        attributes: Vec::new(),
        text: None,
        words: String::new(),
        value: None,
        place: None,
        children: Vec::new(),
    })
}

fn write_attributes(
    element: &web_sys::Element,
    written: &mut Vec<(&'static str, String)>,
    wanted: &[(&'static str, std::borrow::Cow<'_, str>)],
) {
    written.retain(|(name, _)| {
        let stays = wanted.iter().any(|(wanted, _)| wanted == name);
        if !stays {
            element.remove_attribute(name).ok();
        }
        stays
    });
    for (name, value) in wanted {
        match written.iter_mut().find(|(written, _)| written == name) {
            Some((_, written)) if *written == **value => {}
            Some((_, written)) => {
                element.set_attribute(name, value).ok();
                *written = value.to_string();
            }
            None => {
                element.set_attribute(name, value).ok();
                written.push((name, value.to_string()));
            }
        }
    }
}

fn write_value(element: &web_sys::HtmlElement, kind: Kind, value: &str) {
    match kind {
        // `<textarea>` has the same `value`.
        Kind::Node(Tag::Input | Tag::Lines) => element
            .unchecked_ref::<web_sys::HtmlInputElement>()
            .set_value(value),
        Kind::Node(Tag::Block) | Kind::Owner => {}
    }
}

fn read_value(element: &web_sys::HtmlElement, kind: Kind) -> Option<String> {
    match kind {
        Kind::Node(Tag::Input | Tag::Lines) => {
            Some(element.unchecked_ref::<web_sys::HtmlInputElement>().value())
        }
        Kind::Node(Tag::Block) | Kind::Owner => None,
    }
}

/// Where `node` stands in the element of the one it is in.
fn place_of(node: &Node, scale: f64) -> Place {
    if in_line(node) {
        return Place::InLine;
    }
    let (x, y) = origin(node);
    let (from_x, from_y) = node.parent().map_or((0., 0.), |parent| origin(&parent));
    let (width, height) = node
        .raw_bounds()
        .map_or((0., 0.), |bounds| (bounds.width(), bounds.height()));
    Place::At {
        x: round((x - from_x) * scale),
        y: round((y - from_y) * scale),
        width: round(width * scale),
        height: round(height * scale),
    }
}

/// The corner of `node`, or of the nearest it is in that is drawn somewhere.
fn origin(node: &Node) -> (f64, f64) {
    let mut at = Some(*node);
    while let Some(node) = at {
        if let Some(bounds) = node.raw_bounds() {
            return (bounds.x0, bounds.y0);
        }
        at = node.parent();
    }
    (0., 0.)
}

fn in_line(node: &Node) -> bool {
    node.parent().is_some_and(|parent| {
        describe::flows(parent.role(), node.role())
            || (describe::runs_on(parent.role()) && in_line(&parent))
    })
}

/// To a hundredth of a pixel, so an element whose node moved by less is not written.
fn round(pixels: f64) -> f64 {
    (pixels * 100.).round() / 100.
}

fn put(element: &web_sys::HtmlElement, place: Place, from: Option<Place>) {
    match place {
        Place::InLine => element.set_class_name("line"),
        Place::At {
            x,
            y,
            width,
            height,
        } => {
            if from == Some(Place::InLine) {
                element.remove_attribute("class").ok();
            }
            element.style().set_css_text(&format!(
                "left:{x}px;top:{y}px;width:{width}px;height:{height}px"
            ));
        }
    }
}
