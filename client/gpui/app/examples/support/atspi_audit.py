"""Reads the GPUI client's accessibility tree as a screen reader on Linux does, through AT-SPI, and
audits it. The `a11y` example runs this as its child, inside a D-Bus session of its own
(`dbus-run-session`), and talks to it a line of JSON at a time over its standard input and output:

    -> {"cmd": "audit", "screen": "home", "expect": {...}}
    <- {"screen": "home", "violations": [...], "nodes": 123}

It also stands in for the desktop portal's settings (`Portal`), so the app's reading of the
system's contrast is checked against a portal whose answer the example sets (`"cmd": "contrast"`).

It starts the session's AT-SPI bus (`at-spi-bus-launcher`) and turns accessibility on there
(`org.a11y.Status.IsEnabled`), which is what makes AccessKit's adapter in the app build its tree,
then answers "ready". It never touches any bus but the one its session gives it, and stops the
bus launcher and what it started, by process group, when its input closes.
"""

import json
import os
import signal
import subprocess
import sys
import threading
import time

import gi

gi.require_version("Atspi", "2.0")
gi.require_version("Gio", "2.0")
from gi.repository import Atspi, Gio, GLib  # noqa: E402

LAUNCHER = "/usr/lib/at-spi-bus-launcher"


def log(*parts):
    print("atspi:", *parts, file=sys.stderr, flush=True)


def reply(value):
    sys.stdout.write(json.dumps(value) + "\n")
    sys.stdout.flush()


def start_bus():
    """Starts the session's AT-SPI bus and turns accessibility on; answers the launcher."""
    if "ASPEN_A11Y_BUS" not in os.environ:
        sys.exit("atspi_audit.py runs only inside the a11y example's own D-Bus session")
    environment = dict(os.environ, ATSPI_DBUS_IMPLEMENTATION="dbus-daemon")
    launcher = subprocess.Popen(
        [LAUNCHER, "--launch-immediately"],
        env=environment,
        start_new_session=True,
        stdin=subprocess.DEVNULL,
        # The bus and its registry print to their output, which must not reach the answers.
        stdout=sys.stderr,
    )
    session = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    deadline = time.monotonic() + 20
    while True:
        owner = session.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            GLib.Variant("(s)", ("org.a11y.Bus",)),
            GLib.VariantType("(b)"),
            Gio.DBusCallFlags.NONE,
            -1,
            None,
        ).unpack()[0]
        if owner:
            break
        if time.monotonic() > deadline:
            raise SystemExit("the AT-SPI bus launcher did not take org.a11y.Bus")
        time.sleep(0.05)
    session.call_sync(
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.freedesktop.DBus.Properties",
        "Set",
        GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
        None,
        Gio.DBusCallFlags.NONE,
        -1,
        None,
    )
    return launcher


def stop_bus(launcher):
    try:
        os.killpg(launcher.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        launcher.wait(timeout=5)
    except subprocess.TimeoutExpired:
        os.killpg(launcher.pid, signal.SIGKILL)
        launcher.wait()


# The desktop portal's settings -----------------------------------------------------------------

PORTAL_NAME = "org.freedesktop.portal.Desktop"
PORTAL_PATH = "/org/freedesktop/portal/desktop"
SETTINGS = "org.freedesktop.portal.Settings"
APPEARANCE = "org.freedesktop.appearance"
PORTAL_XML = f"""<node><interface name="{SETTINGS}">
  <method name="ReadAll">
    <arg type="as" direction="in"/><arg type="a{{sa{{sv}}}}" direction="out"/>
  </method>
  <method name="Read">
    <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
  </method>
  <method name="ReadOne">
    <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/>
  </method>
  <signal name="SettingChanged"><arg type="s"/><arg type="s"/><arg type="v"/></signal>
  <property name="version" type="u" access="read"/>
</interface></node>"""


class Portal:
    """The portal's `Settings`, holding only `org.freedesktop.appearance`'s `contrast` (0 no
    preference, 1 higher contrast). It answers from a thread of its own, since this process's
    main thread waits on its input. Its name is taken before the app starts, so the app's first
    read finds it."""

    def __init__(self):
        self.contrast = 0
        self.connection = None
        ready = threading.Event()
        threading.Thread(target=self.serve, args=(ready,), daemon=True).start()
        if not ready.wait(10):
            raise SystemExit("the stand-in portal did not start")

    def serve(self, ready):
        context = GLib.MainContext.new()
        context.push_thread_default()
        self.connection = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        interface = Gio.DBusNodeInfo.new_for_xml(PORTAL_XML).interfaces[0]
        self.connection.register_object(PORTAL_PATH, interface, self.call, self.get, None)
        self.connection.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            GLib.Variant("(su)", (PORTAL_NAME, 4)),  # DBUS_NAME_FLAG_DO_NOT_QUEUE
            GLib.VariantType("(u)"),
            Gio.DBusCallFlags.NONE,
            -1,
            None,
        )
        ready.set()
        GLib.MainLoop.new(context, False).run()

    def value(self):
        return GLib.Variant("u", self.contrast)

    def call(self, _connection, _sender, _path, _interface, method, parameters, invocation):
        if method == "ReadAll":
            everything = {APPEARANCE: {"contrast": self.value()}}
            invocation.return_value(GLib.Variant("(a{sa{sv}})", (everything,)))
            return
        namespace, key = parameters.unpack()
        if (namespace, key) != (APPEARANCE, "contrast"):
            invocation.return_dbus_error(
                "org.freedesktop.portal.Error.NotFound", f"no {namespace} {key}"
            )
        elif method == "ReadOne":
            invocation.return_value(GLib.Variant("(v)", (self.value(),)))
        else:
            invocation.return_value(GLib.Variant("(v)", (GLib.Variant("v", self.value()),)))

    def get(self, _connection, _sender, _path, _interface, name):
        return GLib.Variant("u", 2) if name == "version" else None

    def set_contrast(self, contrast):
        self.contrast = contrast
        self.connection.emit_signal(
            None,
            PORTAL_PATH,
            SETTINGS,
            "SettingChanged",
            GLib.Variant("(ssv)", (APPEARANCE, "contrast", self.value())),
        )


# Reading the tree ------------------------------------------------------------------------------

STATES = {
    Atspi.StateType.FOCUSABLE: "focusable",
    Atspi.StateType.FOCUSED: "focused",
    Atspi.StateType.SHOWING: "showing",
    Atspi.StateType.VISIBLE: "visible",
    Atspi.StateType.SELECTED: "selected",
    Atspi.StateType.EXPANDED: "expanded",
    Atspi.StateType.CHECKED: "checked",
    Atspi.StateType.SENSITIVE: "sensitive",
    Atspi.StateType.EDITABLE: "editable",
    Atspi.StateType.INVALID_ENTRY: "invalid",
    Atspi.StateType.MODAL: "modal",
    Atspi.StateType.MULTI_LINE: "multi-line",
    Atspi.StateType.HAS_TOOLTIP: "has-tooltip",
}


def misspelled(accessible):
    """The words of a field a screen reader is told are misspelled, by the attribute browsers give
    them."""
    words, offset, length = [], 0, Atspi.Text.get_character_count(accessible)
    while offset < length:
        attributes, start, end = Atspi.Text.get_attribute_run(accessible, offset, False)
        if (attributes or {}).get("invalid") == "spelling":
            words.append(Atspi.Text.get_text(accessible, start, end))
        offset = max(end, offset + 1)
    return words


def read_node(accessible, depth=0):
    """The node and its subtree as plain data, read afresh from the app."""
    role = accessible.get_role_name()
    states = accessible.get_state_set()
    node = {
        "role": role,
        "name": accessible.get_name() or "",
        "description": accessible.get_description() or "",
        "states": sorted(name for state, name in STATES.items() if states.contains(state)),
        "attributes": dict(accessible.get_attributes() or {}),
        "id": accessible.get_accessible_id() or "",
        "actions": [],
        "children": [],
    }
    action = accessible.get_action_iface()
    if action is not None:
        node["actions"] = [action.get_action_name(i) for i in range(action.get_n_actions())]
    if accessible.get_text_iface() is not None:
        node["text"] = Atspi.Text.get_text(
            accessible, 0, Atspi.Text.get_character_count(accessible)
        )
        if role in ENTRIES:
            node["misspelled"] = misspelled(accessible)
    if accessible.get_value_iface() is not None:
        node["value"] = Atspi.Value.get_current_value(accessible)
    labelled_by = []
    for relation in accessible.get_relation_set() or []:
        if relation.get_relation_type() == Atspi.RelationType.LABELLED_BY:
            for index in range(relation.get_n_targets()):
                target = relation.get_target(index)
                labelled_by.append(target.get_name() or "")
    node["labelled_by"] = labelled_by
    if depth > 200:
        raise SystemExit("the tree is deeper than 200 nodes; is it a cycle?")
    for index in range(accessible.get_child_count()):
        child = accessible.get_child_at_index(index)
        if child is not None:
            node["children"].append(read_node(child, depth + 1))
    return node


def application(pid):
    """The app's root on the AT-SPI desktop, found by its process."""
    desktop = Atspi.get_desktop(0)
    for index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(index)
        if app is not None and app.get_process_id() == pid:
            app.set_cache_mask(Atspi.Cache.NONE)
            app.clear_cache()
            return app
    return None


def find_accessible(accessible, role, name):
    """The first node under `accessible` of `role` named `name`, in the tree's order."""
    if accessible.get_role_name() == role and (accessible.get_name() or "") == name:
        return accessible
    for index in range(accessible.get_child_count()):
        child = accessible.get_child_at_index(index)
        found = child is not None and find_accessible(child, role, name)
        if found:
            return found
    return None


def press(pid, role, name):
    """Does the first action of the node of `role` named `name`, as a screen reader's activate
    does: the one a control offers to press it."""
    found = find_accessible(find_application(pid), role, name)
    if found is None:
        raise LookupError(f"no {role} named {name!r}")
    action = found.get_action_iface()
    if action is None or action.get_n_actions() == 0:
        raise LookupError(f"the {role} named {name!r} offers no action")
    return action.do_action(0)


def accessibles(accessible, role):
    """Every node under `accessible` of `role`, in the tree's order, those within another left out."""
    if accessible.get_role_name() == role:
        yield accessible
        return
    for index in range(accessible.get_child_count()):
        child = accessible.get_child_at_index(index)
        if child is not None:
            yield from accessibles(child, role)


def reach(pid, role, at, focus):
    """Has the app bring the node at `at` among those of `role` (from the last when negative) into
    view, or give it focus, as a screen reader moving to it does."""
    found = list(accessibles(find_application(pid), role))[at]
    component = found.get_component_iface()
    if focus:
        return component.grab_focus()
    return component.scroll_to(Atspi.ScrollType.ANYWHERE)


# Keyboard focus -------------------------------------------------------------------------------


def modal(app):
    """The open modal (a dialog, an open popover) that Tab is kept within: of several, the last in
    the tree's order, which is the one drawn over the rest, whether within one or beside it; None
    when there is none."""
    last, waiting = None, [app]
    while waiting:
        node = waiting.pop()
        states = node.get_state_set()
        if states.contains(Atspi.StateType.MODAL) and states.contains(Atspi.StateType.SHOWING):
            last = node
        children = range(node.get_child_count())
        waiting.extend(filter(None, map(node.get_child_at_index, reversed(children))))
    return last


def stops(pid):
    """What the keyboard ought to reach in the window: every enabled control on screen that can take
    focus and be pressed, each by the path that is its own for as long as it is in the tree, and the
    one with focus. A message is one, and what is in it left out, whose controls are stops only
    while focus is in it. While a modal is open, only what is in it, which keeps Tab within."""
    found, focused = [], None
    app = find_application(pid)
    waiting = [modal(app) or app]
    while waiting:
        node = waiting.pop()
        states = node.get_state_set()
        role = node.get_role_name()
        action = node.get_action_iface()
        at = {"path": node.path, "role": role, "name": node.get_name() or ""}
        if states.contains(Atspi.StateType.FOCUSED) and role != "frame":
            focused = at
        needed = (Atspi.StateType.FOCUSABLE, Atspi.StateType.SENSITIVE, Atspi.StateType.SHOWING)
        if all(states.contains(state) for state in needed):
            if action is not None and action.get_n_actions() > 0 and role != "article":
                found.append(at)
        if role != "article":
            children = range(node.get_child_count())
            waiting.extend(filter(None, map(node.get_child_at_index, reversed(children))))
    return {"stops": found, "focused": focused}


def focus_within(pid, path):
    """Whether keyboard focus is on the node at `path` or on one beneath it."""
    waiting = [find_application(pid)]
    while waiting:
        node = waiting.pop()
        focused = node.get_state_set().contains(Atspi.StateType.FOCUSED)
        if focused and node.get_role_name() != "frame":
            while node is not None:
                if node.path == path:
                    return True
                node = node.get_parent()
            return False
        waiting.extend(filter(None, map(node.get_child_at_index, range(node.get_child_count()))))
    return False


def walk(node, ancestors=()):
    yield node, ancestors
    for child in node["children"]:
        yield from walk(child, ancestors + (node,))


# Auditing the tree ----------------------------------------------------------------------------
#
# The rules are axe's, as far as AT-SPI can tell them apart, read from what a screen reader
# reads: names, roles, states, actions, landmarks (`xml-roles`), and heading levels (`level`),
# the last two of which Aspen's fork of AccessKit's AT-SPI layer writes. Each answers a list of
# "rule: where: what" lines.

# Roles a person operates, which must be named, and offer an action unless disabled, and only then.
CONTROLS = {
    "button",
    "toggle button",
    "push button",
    "link",
    "check box",
    "radio button",
    "menu item",
    "check menu item",
    "radio menu item",
    "page tab",
    "combo box",
    "switch",
}
# Those of them the keyboard reaches each by its own focus, as it does not a menu's items, which the
# menu has the focus for.
FOCUSED = {"button", "toggle button", "push button", "link", "check box", "radio button", "switch"}
ENTRIES = {"entry", "password text", "text", "spin button", "slider"}
# Floating layers, drawn over the page rather than in it, which the web client's axe audit also
# leaves out of the landmark rule: what is in one needs no landmark.
CONTAINERS_OF_CONTENT = {"dialog", "alert", "alert dialog", "file chooser", "menu"}
CONTENT = {
    "heading",
    "label",
    "paragraph",
    "article",
    "image",
    "link",
    "button",
    "toggle button",
    "entry",
    "password text",
    "list",
    "list box",
    "table",
    "static",
}
# The landmarks a region must be named to be one (ARIA's region, and those axe asks names of
# when there are several), and those a page has at most one of.
NAMED_LANDMARKS = {"region", "navigation", "complementary", "form", "search"}


def xml_role(node):
    return node["attributes"].get("xml-roles", "")


def is_landmark(node):
    return node["role"] == "landmark"


def where(node, ancestors):
    path = [f"{a['role']} {a['name']!r}" for a in ancestors[2:] if a["name"]]
    return " > ".join(path + [f"{node['role']} {node['name']!r}"])


def audit(tree, expect):
    """Every violation of the rules in `tree`, the app's root as `read_node` gives it."""
    problems = []

    def problem(rule, node, ancestors, what):
        problems.append(f"{rule}: {where(node, ancestors)}: {what}")

    frames = tree["children"]
    if len(frames) != 1:
        problems.append(f"window: the app has {len(frames)} windows, not one")
    for frame in frames:
        if not frame["name"].strip():
            problem("document-title", frame, (), "the window has no title")
    mains = []
    landmarks = {}
    for node, ancestors in walk(tree):
        if not ancestors:
            continue
        name = node["name"].strip()
        states = set(node["states"])
        # A combo box typed into is a field its list belongs to, typed into rather than pressed.
        typed_combo_box = node["role"] == "combo box" and "editable" in states
        role = "entry" if typed_combo_box else node["role"]
        enabled = "sensitive" in states
        in_landmark = any(
            is_landmark(a) or a["role"] in CONTAINERS_OF_CONTENT or "live" in a["attributes"]
            for a in ancestors
        )
        menu_in_dialog = role == "dialog" and [c["role"] for c in node["children"]] == ["menu"]
        if menu_in_dialog:
            # A menu needs no dialog around it: a screen reader says "dialog" before the menu.
            problem("menu-in-dialog", node, ancestors, "a menu inside a dialog")
        elif role in CONTROLS or role in ENTRIES or "focusable" in states or node["actions"]:
            named = name or (
                role in ENTRIES and node["attributes"].get("placeholder-text", "").strip()
            )
            if not named and role not in ("frame", "list box", "list", "panel", "article"):
                problem("name", node, ancestors, "a control with no accessible name")
        if role in CONTROLS and enabled and not node["actions"]:
            problem("action", node, ancestors, "a control that offers no action to press it")
        if role in CONTROLS and not enabled and node["actions"]:
            problem("disabled", node, ancestors, "a disabled control that offers a press")
        if role in FOCUSED and node["actions"] and "focusable" not in states:
            problem("keyboard", node, ancestors, "a control that can be pressed and not focused")
        if role == "image" and not name:
            problem("image-alt", node, ancestors, "an image neither named nor left out")
        if role == "heading" and not name:
            problem("empty-heading", node, ancestors, "a heading with no text")
        if role == "label" and not name:
            problem("empty-label", node, ancestors, "text with nothing in it")
        if role in ("dialog", "alert dialog", "alert") and not name and not menu_in_dialog:
            problem("dialog-name", node, ancestors, "a dialog with no name")
        if role == "list item" and not any(
            a["role"] in ("list", "list box", "tree", "menu") for a in ancestors[-2:]
        ):
            problem("listitem", node, ancestors, "a list item outside a list")
        if is_landmark(node):
            kind = xml_role(node)
            if not kind:
                problem("landmark-kind", node, ancestors, "a landmark that says no kind")
            if kind == "main":
                mains.append(node)
            if kind in NAMED_LANDMARKS and not name:
                problem("landmark-name", node, ancestors, f"a {kind} with no name")
            landmarks.setdefault((kind, name), []).append(node)
            headings = [n for n, _ in walk(node) if n["role"] == "heading"]
            if kind != "main" and headings and headings[0]["name"].strip() != name:
                problem(
                    "landmark-heading",
                    node,
                    ancestors,
                    f"named {name!r}, not by its title {headings[0]['name']!r}",
                )
        elif (
            role in CONTENT
            and name
            and not in_landmark
            and not any(a["role"] in CONTENT and a["name"] for a in ancestors)
        ):
            # Only the outermost: what lies inside it is outside with it.
            problem("region", node, ancestors, "content outside every landmark")
    live = [n for n, _ in walk(tree) if n["attributes"].get("live") == "polite"]
    if len(live) != 1:
        problems.append(f"live-region: {len(live)} polite live regions, not the one announcer")
    if len(mains) != 1 and not expect.get("no_main"):
        problems.append(f"landmark-one-main: {len(mains)} main landmarks, not one")
    if not expect.get("no_heading_one") and not any(
        n["role"] == "heading" and n["attributes"].get("level") == "1" for n, _ in walk(tree)
    ):
        problems.append("page-has-heading-one: no heading of level 1 titles the page")
    for (kind, name), nodes in landmarks.items():
        if len(nodes) > 1:
            problems.append(f"landmark-unique: {len(nodes)} {kind} landmarks named {name!r}")
    ids = {}
    for node, _ in walk(tree):
        if node["id"]:
            ids[node["id"]] = ids.get(node["id"], 0) + 1
    for identifier, count in ids.items():
        if count > 1:
            problems.append(f"duplicate-id: {count} nodes with the id {identifier!r}")
    for check in expect.get("named", []):
        found = [
            n
            for n, _ in walk(tree)
            if n["role"] == check["role"]
            and n["name"] == check["name"]
            and xml_role(n) == check.get("kind", xml_role(n))
            and n["attributes"].get("level") == check.get("level", n["attributes"].get("level"))
        ]
        if not found:
            problems.append(f"expected: no {check} in the tree")
    said = [word for n, _ in walk(tree) for word in n.get("misspelled", [])]
    if said != expect.get("misspelled", []):
        problems.append(f"misspelled: {said} are said to be, not {expect.get('misspelled', [])}")
    for name in expect.get("absent", []):
        if any(n["name"] == name for n, _ in walk(tree)):
            problems.append(f"absent: {name!r} is in the tree")
    return problems


# Announcements --------------------------------------------------------------------------------

POLITENESS = {1: "polite", 2: "assertive"}
heard = []


def on_announcement(event):
    heard.append(
        {
            "text": event.any_data if isinstance(event.any_data, str) else str(event.any_data),
            "politeness": POLITENESS.get(event.detail1, str(event.detail1)),
            "source": event.source.get_role_name() if event.source is not None else "",
        }
    )


def pump(seconds):
    """Delivers the events the bus holds for `seconds`."""
    context = GLib.MainContext.default()
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        while context.iteration(False):
            pass
        time.sleep(0.01)


def find_application(pid):
    deadline = time.monotonic() + 20
    app = application(pid)
    while app is None and time.monotonic() < deadline:
        time.sleep(0.1)
        app = application(pid)
    if app is None:
        raise LookupError(f"no application of process {pid} on the AT-SPI desktop")
    return app


# What a screen reader holds --------------------------------------------------------------------
#
# libatspi keeps one object for a node's path as long as anyone holds it, and Orca holds what it has
# spoken of. Told that the node is removed, that object is defunct until the app is heard to add the
# node again, and Orca says nothing of a defunct object, though the app answers for it. The audits
# hold nothing between them and read past the cache, so this is where such a node shows.


def nodes(accessible):
    """`accessible` and every node under it, in the tree's order."""
    yield accessible
    for index in range(accessible.get_child_count()):
        child = accessible.get_child_at_index(index)
        if child is not None:
            yield from nodes(child)


def hold(pid):
    """The app and every node it has now, its states read, held through libatspi's cache until
    `application` is next asked for the app; and those of them defunct already."""
    app = find_application(pid)
    app.set_cache_mask(Atspi.Cache.ALL)
    held = list(nodes(app))
    return held, [node for node in held if is_defunct(node)]


def is_defunct(node):
    return node.get_state_set().contains(Atspi.StateType.DEFUNCT)


def defunct(held, before):
    """The nodes in the tree now that are defunct to whoever has `held` it, but those defunct
    `before`, and how many of the nodes in the tree they held."""
    tree = list(nodes(held[0]))
    dead = [node for node in tree if is_defunct(node) and node not in before]
    return {
        "defunct": [f"{node.get_role_name()} {node.get_name()!r}" for node in dead],
        "held": sum(node in held for node in tree),
    }


def main():
    pid = int(sys.argv[1])
    launcher = start_bus()
    portal = Portal()
    try:
        Atspi.init()
        listener = Atspi.EventListener.new(on_announcement)
        listener.register("object:announcement")
        # Asked for only so that the bus sends them, which is what libatspi's cache follows
        # (`hold`): Orca asks for these too.
        followed = Atspi.EventListener.new(lambda event: None)
        for event in ("object:state-changed", "object:children-changed"):
            followed.register(event)
        held, before = [], []
        reply({"ready": True})
        for line in sys.stdin:
            request = json.loads(line)
            try:
                if request["cmd"] == "dump":
                    reply({"tree": read_node(find_application(pid))})
                elif request["cmd"] == "audit":
                    tree = read_node(find_application(pid))
                    reply(
                        {
                            "violations": audit(tree, request.get("expect", {})),
                            "tree": tree,
                        }
                    )
                elif request["cmd"] == "press":
                    reply({"pressed": press(pid, request["role"], request["name"])})
                elif request["cmd"] == "reach":
                    at, focus = request["at"], request["focus"]
                    reply({"reached": reach(pid, request["role"], at, focus)})
                elif request["cmd"] == "stops":
                    reply(stops(pid))
                elif request["cmd"] == "within":
                    reply({"within": focus_within(pid, request["path"])})
                elif request["cmd"] == "hold":
                    held, before = hold(pid)
                    reply({"held": len(held)})
                elif request["cmd"] == "held":
                    pump(0.5)
                    reply(defunct(held, before))
                elif request["cmd"] == "contrast":
                    portal.set_contrast(request["value"])
                    reply({"contrast": request["value"]})
                elif request["cmd"] == "heard":
                    pump(request.get("seconds", 0.5))
                    reply({"heard": heard[:]})
                    heard.clear()
                else:
                    reply({"error": f"unknown command {request['cmd']!r}"})
            except LookupError as error:
                reply({"error": str(error)})
    finally:
        stop_bus(launcher)


if __name__ == "__main__":
    main()
