// Whether a browser hands assistive technology the tree the app built: every node of it, as the role
// it has, with its name and states, in its order. The app's side is the tree it exports
// (`App.tree`), and the browser's is what Chromium computed from the elements over the canvas
// (`accesskit_dom`), read through its DevTools protocol.

/**
 * What Chromium calls an element of each role the app uses. A role missing here fails the check,
 * so one the app takes up is decided on rather than passed over; `undefined` where the role is said
 * to nobody (a container that only places what is in it).
 */
const ROLES = {
  Window: undefined,
  GenericContainer: undefined,
  ScrollView: undefined,
  ListMarker: undefined,
  Label: "generic",
  Paragraph: "paragraph",
  Code: "code",
  Blockquote: "blockquote",
  Alert: "alert",
  AlertDialog: "alertdialog",
  Article: "article",
  Button: "button",
  Cell: "cell",
  CheckBox: "checkbox",
  ColumnHeader: "columnheader",
  ComboBox: "combobox",
  Complementary: "complementary",
  DateInput: "textbox",
  DateTimeInput: "textbox",
  Dialog: "dialog",
  Document: "document",
  EditableComboBox: "combobox",
  EmailInput: "textbox",
  Form: "form",
  Grid: "grid",
  GridCell: "gridcell",
  Group: "group",
  Heading: "heading",
  Iframe: "Iframe",
  Image: "image",
  Link: "link",
  List: "list",
  ListBox: "listbox",
  ListBoxOption: "option",
  ListItem: "listitem",
  Log: "log",
  Main: "main",
  Menu: "menu",
  MenuItem: "menuitem",
  MenuItemCheckBox: "menuitemcheckbox",
  MenuItemRadio: "menuitemradio",
  Meter: "meter",
  MultilineTextInput: "textbox",
  Navigation: "navigation",
  Note: "note",
  PasswordInput: "textbox",
  PhoneNumberInput: "textbox",
  ProgressIndicator: "progressbar",
  RadioButton: "radio",
  RadioGroup: "radiogroup",
  Region: "region",
  Row: "row",
  SearchInput: "searchbox",
  Slider: "slider",
  SpinButton: "spinbutton",
  Splitter: "separator",
  Status: "status",
  Switch: "switch",
  Tab: "tab",
  TabList: "tablist",
  TabPanel: "tabpanel",
  Table: "table",
  TextInput: "textbox",
  Toolbar: "toolbar",
  Tooltip: "tooltip",
  Tree: "tree",
  TreeItem: "treeitem",
  UrlInput: "textbox",
};

/** The roles whose name is only that of a landmark or a group, which a browser drops unnamed. */
const NAMELESS = new Set(["Group", "Region", "Form"]);

/**
 * The roles ARIA gives no name from what they hold. One holding nothing has its name as its words,
 * which is what is read of it and announced.
 */
const READ = new Set([
  "Alert",
  "Article",
  "Blockquote",
  "Code",
  "ListItem",
  "Log",
  "Note",
  "Status",
]);

/** The roles kept as one element, whatever the app builds in them. */
const WHOLE = /Input$|^EditableComboBox$|^Slider$/;

/** What a DevTools node says under an attribute, whose names and values it lists in turn. */
function attribute({ attributes = [] }, wanted) {
  const at = attributes.findIndex((name, index) => index % 2 === 0 && name === wanted);
  return at < 0 ? undefined : attributes[at + 1];
}

/** Every element of the page by its `id`, as Chromium's accessibility tree has it. */
async function computed(app) {
  const session = await app.context.newCDPSession(app.page);
  const { root } = await session.send("DOM.getDocument", { depth: -1 });
  const { nodes } = await session.send("Accessibility.getFullAXTree");
  await session.detach();
  const by_node = new Map(nodes.map((node) => [node.backendDOMNodeId, node]));
  const by_id = new Map();
  let order = 0;
  const visit = (element) => {
    const id = attribute(element, "id");
    if (id !== undefined) {
      const texts = (element.children ?? []).filter((child) => child.nodeName === "#text");
      by_id.set(id, {
        node: by_node.get(element.backendNodeId),
        order: order++,
        words: texts.map((text) => text.nodeValue).join(""),
        owns: attribute(element, "aria-owns"),
      });
    }
    (element.children ?? []).forEach(visit);
  };
  visit(root);
  return by_id;
}

/** What differs between the app's tree and what a browser hands on of it, each as a sentence. */
export async function differences(app) {
  const tree = await app.tree();
  const by_key = new Map(tree.nodes.map((node) => [node.key, node]));
  const elements = await computed(app);
  const found = [];
  let last = -1;
  const visit = (node) => {
    const { role, aria } = node;
    const said = `${role} ${JSON.stringify(node.name ?? "")}`;
    if (!(role in ROLES)) {
      found.push(`${said}: the driver does not say what a browser should make of ${role}`);
      return;
    }
    if (aria.hidden) {
      return;
    }
    const id = `node-${node.id}`;
    const own = elements.get(id);
    if (!own) {
      found.push(`${said}: no element`);
      return;
    }
    if (own.order < last) {
      found.push(`${said}: read before what it comes after`);
    }
    last = own.order;
    // The focused field is the one typed through.
    const typed =
      WHOLE.test(role) && node === tree.focused
        ? ["typed-line", "typed-lines"]
            .map((id) => elements.get(id))
            .find((element) => element?.node && !element.node.ignored)
        : undefined;
    // A page is shown in an element of its own, read where the app's is, which owns it.
    const page = role === "Iframe" ? elements.get(own.owns) : undefined;
    if (page && page.node?.parentId !== own.node?.nodeId) {
      found.push(`${said}: its page is read somewhere else`);
    }
    const element = (page ?? typed ?? own).node;
    // ARIA has a checked state on the item of a menu that is an option, and on no other.
    const option = role === "MenuItem" && aria.toggled !== undefined;
    const known = option ? "menuitemcheckbox" : ROLES[role];
    const expected = NAMELESS.has(role) && !aria.label ? undefined : known;
    const actual = element && !element.ignored ? element.role.value : undefined;
    const holds = node.children.some((child) => by_key.has(child));
    if (role === "Label" || (READ.has(role) && !holds)) {
      if (own.words !== (aria.value ?? aria.label ?? "")) {
        found.push(`${said}: its words are ${JSON.stringify(own.words)}`);
      }
    }
    if (role === "Label") {
      // Nothing is made of its role: its words are read where they stand.
    } else if (expected !== undefined) {
      if (actual !== expected) {
        found.push(`${said}: a browser says ${actual}, not ${expected}`);
      } else {
        const named = { ...aria, label: READ.has(role) && !holds ? undefined : aria.label };
        states(said, named, element, found);
      }
    }
    if (!WHOLE.test(role)) {
      for (const child of node.children) {
        const drawn = by_key.get(child);
        if (drawn) {
          visit(drawn);
        }
      }
    }
  };
  visit(by_key.get(tree.raw.root));
  return found;
}

/** What `element` says of itself that is not what the app says of it. */
function states(said, aria, element, found) {
  const computed = Object.fromEntries(
    (element.properties ?? []).map(({ name, value }) => [name, value.value]),
  );
  const same = (what, expected, actual) => {
    if (expected !== undefined && String(expected) !== String(actual)) {
      found.push(`${said}: its ${what} is ${actual}, not ${expected}`);
    }
  };
  const unspaced = (text) => text?.replace(/\s+/g, " ").trim();
  same("name", unspaced(aria.label), unspaced(element.name?.value));
  same("level", aria.level, computed.level);
  same("expanded state", aria.expanded, computed.expanded);
  const toggled = { True: "true", False: "false", Mixed: "mixed" }[aria.toggled];
  same("toggled state", toggled, computed.pressed ?? computed.checked);
  same("disabled state", aria.disabled ?? false, computed.disabled ?? false);
  if ("selected" in computed) {
    same("selected state", aria.selected, computed.selected);
  }
  if (element.role.value !== "textbox") {
    same("value", aria.numeric_value, element.value?.value);
  }
}

/**
 * The elements that do not stand where the app draws what they are, each as a sentence: a screen
 * reader's highlight, and a press it makes by position, go where the element is.
 */
export async function misplaced(app) {
  const tree = await app.tree();
  const places = await app.page.evaluate(() =>
    Object.fromEntries(
      [...document.querySelectorAll("[data-accesskit] [id^=node-]:not(.line)")].map((element) => {
        const { x, y, width, height } = element.getBoundingClientRect();
        return [element.id, [x, y, width, height]];
      }),
    ),
  );
  const found = [];
  for (const node of tree.nodes) {
    const place = places[`node-${node.id}`];
    const { x, y, width, height } = node.bounds;
    if (!place || !node.raw.bounds) {
      continue;
    }
    // An element is never less than a pixel, which a screen reader would pass over as hidden.
    const drawn = [x, y, Math.max(width, 1), Math.max(height, 1)];
    if (drawn.some((at, side) => Math.abs(at - place[side]) > 0.6)) {
      found.push(`${node.role} ${JSON.stringify(node.name ?? "")}: at ${place}, drawn at ${drawn}`);
    }
  }
  return found;
}
