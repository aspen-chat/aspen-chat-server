//! What a node of the tree is in a page: its element, its ARIA role and attributes, and its words.

use accesskit::{
    Action, AriaCurrent, AutoComplete, HasPopup, Invalid, Live, Orientation, Role, SortDirection,
    TextDirection, Toggled,
};
use accesskit_consumer::Node;
use std::borrow::Cow;

/// What a role becomes in a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Nothing of its own: a run of a text field's value, which the field's element holds whole.
    Run,
    /// Text where it stands, of a role ARIA lets nobody name: its label and value are its words.
    Words(Option<&'static str>),
    /// Named by what it holds. With nothing in it, its label is its words rather than a name laid
    /// over it, since screen readers read a page by its words and announce a live region's.
    Contents(&'static str),
    /// Named by its label alone: what it holds, if anything, is read after it.
    Labelled(&'static str),
    /// A text field, of this `type`.
    Field(&'static str),
    /// A text field of several lines.
    Lines,
    /// A text field that opens a list of suggestions.
    ComboField,
    /// A value dragged along a track, which a screen reader moves by a step at a time.
    Slider,
}

/// What `role` becomes in a page. Every role is named, so one AccessKit adds is decided here rather
/// than read as nothing.
pub fn shape(role: Role) -> Shape {
    use Shape::{ComboField, Contents, Field, Labelled, Lines, Run, Slider, Words};
    match role {
        Role::TextRun => Run,

        Role::Unknown
        | Role::Label
        | Role::ListMarker
        | Role::GenericContainer
        | Role::Pane
        | Role::LayoutTable
        | Role::LayoutTableRow
        | Role::LayoutTableCell
        | Role::Abbr
        | Role::Caret
        | Role::IframePresentational
        | Role::ImeCandidate
        | Role::Keyboard
        | Role::Legend
        | Role::LineBreak
        | Role::Ruby
        | Role::RubyAnnotation
        | Role::ScrollView
        | Role::Section
        | Role::SectionFooter
        | Role::SectionHeader
        | Role::TitleBar
        | Role::Window
        | Role::PdfActionableHighlight
        | Role::PdfRoot => Words(None),
        Role::Paragraph => Words(Some("paragraph")),
        Role::Caption | Role::FigureCaption => Words(Some("caption")),
        Role::Code => Words(Some("code")),
        Role::ContentDeletion => Words(Some("deletion")),
        Role::ContentInsertion => Words(Some("insertion")),
        Role::Emphasis => Words(Some("emphasis")),
        Role::Strong => Words(Some("strong")),
        Role::Mark => Words(Some("mark")),
        Role::Suggestion => Words(Some("suggestion")),
        Role::Definition => Words(Some("definition")),
        Role::Term => Words(Some("term")),
        Role::Time => Words(Some("time")),

        Role::Cell => Contents("cell"),
        Role::GridCell => Contents("gridcell"),
        Role::Row => Contents("row"),
        Role::RowHeader => Contents("rowheader"),
        Role::ColumnHeader => Contents("columnheader"),
        Role::Link => Contents("link"),
        Role::ListItem => Contents("listitem"),
        Role::TreeItem => Contents("treeitem"),
        Role::ListBoxOption | Role::MenuListOption => Contents("option"),
        Role::MenuItem => Contents("menuitem"),
        Role::MenuItemCheckBox => Contents("menuitemcheckbox"),
        Role::MenuItemRadio => Contents("menuitemradio"),
        Role::CheckBox => Contents("checkbox"),
        Role::RadioButton => Contents("radio"),
        Role::Switch => Contents("switch"),
        Role::Button | Role::DefaultButton | Role::DisclosureTriangle | Role::ColorWell => {
            Contents("button")
        }
        Role::Tab => Contents("tab"),
        Role::Heading => Contents("heading"),
        Role::Tooltip => Contents("tooltip"),
        Role::Alert => Contents("alert"),
        Role::Status => Contents("status"),
        Role::Log | Role::Terminal => Contents("log"),
        Role::Marquee => Contents("marquee"),
        Role::Timer => Contents("timer"),
        Role::Note => Contents("note"),
        Role::Comment => Contents("comment"),
        Role::Article => Contents("article"),
        Role::Blockquote => Contents("blockquote"),

        Role::Image | Role::Canvas | Role::SvgRoot => Labelled("img"),
        Role::Math => Labelled("math"),
        Role::RowGroup => Labelled("rowgroup"),
        Role::List => Labelled("list"),
        Role::Table => Labelled("table"),
        Role::Grid | Role::ListGrid => Labelled("grid"),
        Role::TreeGrid => Labelled("treegrid"),
        Role::Menu => Labelled("menu"),
        Role::MenuBar => Labelled("menubar"),
        Role::ListBox | Role::MenuListPopup => Labelled("listbox"),
        Role::Tree => Labelled("tree"),
        Role::TabList => Labelled("tablist"),
        Role::TabPanel => Labelled("tabpanel"),
        Role::RadioGroup => Labelled("radiogroup"),
        Role::ComboBox => Labelled("combobox"),
        Role::AlertDialog => Labelled("alertdialog"),
        Role::Dialog => Labelled("dialog"),
        Role::Application => Labelled("application"),
        Role::Document | Role::RootWebArea => Labelled("document"),
        Role::Feed => Labelled("feed"),
        Role::Figure => Labelled("figure"),
        Role::Group
        | Role::Details
        | Role::DescriptionList
        | Role::Audio
        | Role::Video
        | Role::EmbeddedObject
        | Role::PluginObject
        | Role::Iframe
        | Role::WebView => Labelled("group"),
        Role::Banner | Role::Header => Labelled("banner"),
        Role::Complementary => Labelled("complementary"),
        Role::ContentInfo | Role::Footer => Labelled("contentinfo"),
        Role::Form => Labelled("form"),
        Role::Main => Labelled("main"),
        Role::Navigation => Labelled("navigation"),
        Role::Region => Labelled("region"),
        Role::Search => Labelled("search"),
        Role::Toolbar => Labelled("toolbar"),
        Role::Meter => Labelled("meter"),
        Role::ProgressIndicator => Labelled("progressbar"),
        Role::ScrollBar => Labelled("scrollbar"),
        Role::SpinButton => Labelled("spinbutton"),
        Role::Splitter => Labelled("separator"),

        // A date or a number is the text the app shows of it, which a browser's own control for
        // one would refuse or write another way.
        Role::TextInput
        | Role::DateInput
        | Role::DateTimeInput
        | Role::WeekInput
        | Role::MonthInput
        | Role::TimeInput
        | Role::NumberInput => Field("text"),
        Role::SearchInput => Field("search"),
        Role::EmailInput => Field("email"),
        Role::PasswordInput => Field("password"),
        Role::PhoneNumberInput => Field("tel"),
        Role::UrlInput => Field("url"),
        Role::MultilineTextInput => Lines,
        Role::EditableComboBox => ComboField,
        Role::Slider => Slider,

        Role::GraphicsDocument => Labelled("graphics-document"),
        Role::GraphicsObject => Labelled("graphics-object"),
        Role::GraphicsSymbol => Labelled("graphics-symbol"),

        Role::DocAbstract => Labelled("doc-abstract"),
        Role::DocAcknowledgements => Labelled("doc-acknowledgments"),
        Role::DocAfterword => Labelled("doc-afterword"),
        Role::DocAppendix => Labelled("doc-appendix"),
        Role::DocBackLink => Contents("doc-backlink"),
        Role::DocBiblioEntry => Contents("doc-biblioentry"),
        Role::DocBibliography => Labelled("doc-bibliography"),
        Role::DocBiblioRef => Contents("doc-biblioref"),
        Role::DocChapter => Labelled("doc-chapter"),
        Role::DocColophon => Labelled("doc-colophon"),
        Role::DocConclusion => Labelled("doc-conclusion"),
        Role::DocCover => Labelled("doc-cover"),
        Role::DocCredit => Labelled("doc-credit"),
        Role::DocCredits => Labelled("doc-credits"),
        Role::DocDedication => Labelled("doc-dedication"),
        Role::DocEndnote => Contents("doc-endnote"),
        Role::DocEndnotes => Labelled("doc-endnotes"),
        Role::DocEpigraph => Labelled("doc-epigraph"),
        Role::DocEpilogue => Labelled("doc-epilogue"),
        Role::DocErrata => Labelled("doc-errata"),
        Role::DocExample => Labelled("doc-example"),
        Role::DocFootnote => Contents("doc-footnote"),
        Role::DocForeword => Labelled("doc-foreword"),
        Role::DocGlossary => Labelled("doc-glossary"),
        Role::DocGlossRef => Contents("doc-glossref"),
        Role::DocIndex => Labelled("doc-index"),
        Role::DocIntroduction => Labelled("doc-introduction"),
        Role::DocNoteRef => Contents("doc-noteref"),
        Role::DocNotice => Labelled("doc-notice"),
        Role::DocPageBreak => Labelled("doc-pagebreak"),
        Role::DocPageFooter => Labelled("doc-pagefooter"),
        Role::DocPageHeader => Labelled("doc-pageheader"),
        Role::DocPageList => Labelled("doc-pagelist"),
        Role::DocPart => Labelled("doc-part"),
        Role::DocPreface => Labelled("doc-preface"),
        Role::DocPrologue => Labelled("doc-prologue"),
        Role::DocPullquote => Contents("doc-pullquote"),
        Role::DocQna => Labelled("doc-qna"),
        Role::DocSubtitle => Contents("doc-subtitle"),
        Role::DocTip => Labelled("doc-tip"),
        Role::DocToc => Labelled("doc-toc"),
    }
}

/// The element a node is kept as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Block,
    /// `<input>`, whose `type` is among its attributes.
    Input,
    /// `<textarea>`.
    Lines,
}

/// The field the keyboard types into, which stands for the focused text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conduit {
    /// One line of text.
    Line,
    /// One line nobody may be read: screen readers say of each key only that it was pressed.
    Secret,
    /// Several lines.
    Lines,
}

/// What a node is in the page.
#[derive(Debug, PartialEq)]
pub struct Described<'a> {
    pub tag: Tag,
    /// Its attributes, each once, in an order that is the same for the same node.
    pub attributes: Vec<(&'static str, Cow<'a, str>)>,
    /// The words it holds itself, before the elements in it.
    pub text: Cow<'a, str>,
    /// What is typed or set in it, for a field or a slider.
    pub value: Option<Cow<'a, str>>,
}

impl Described<'_> {
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(named, _)| *named == name)
            .map(|(_, value)| &**value)
    }
}

/// The `id` of the element `node` is kept as, by which other elements name it.
pub fn element_id(node: accesskit::NodeId) -> String {
    format!("node-{}", node.0)
}

/// The conduit a focused text field of `role` types through; `None` for what is no text field.
pub fn conduit(role: Role) -> Option<Conduit> {
    match shape(role) {
        Shape::Field("password") => Some(Conduit::Secret),
        Shape::Field(_) | Shape::ComboField => Some(Conduit::Line),
        Shape::Lines => Some(Conduit::Lines),
        Shape::Run | Shape::Words(_) | Shape::Contents(_) | Shape::Labelled(_) | Shape::Slider => {
            None
        }
    }
}

/// Whether a node in `parent` is read as part of its text, in the line, rather than as something
/// standing beside it: the words, links, and people of a paragraph.
pub fn flows(parent: Role, node: Role) -> bool {
    matches!(
        shape(parent),
        Shape::Words(Some(_)) | Shape::Contents("heading" | "link")
    ) && matches!(
        shape(node),
        Shape::Words(_) | Shape::Contents("link" | "button") | Shape::Labelled("img")
    )
}

/// Whether what stands in a node of `role`, itself in the line of a paragraph, stands in it too.
pub fn runs_on(role: Role) -> bool {
    matches!(
        shape(role),
        Shape::Words(_) | Shape::Contents("link" | "button")
    )
}

/// Whether what `node` holds is kept as elements of their own. A text field's text is its value,
/// and a slider's thumbs are one value.
pub fn holds_elements(node: &Node) -> bool {
    match shape(node.role()) {
        Shape::Words(_) | Shape::Contents(_) | Shape::Labelled(_) => true,
        Shape::Run | Shape::Field(_) | Shape::Lines | Shape::ComboField | Shape::Slider => false,
    }
}

/// The `id` of the element that shows the page an `Iframe` node stands for, where the app put one
/// elsewhere in the document and gave the node that name (`author_id`).
fn owned<'a>(node: &Node<'a>) -> Option<&'a str> {
    (node.role() == Role::Iframe)
        .then(|| node.data().author_id())
        .flatten()
}

/// What `node` is in the page. `conduit` is the field standing for it while the keyboard types into
/// it, whose own element then says everything but what is typed, which the field holds.
pub fn describe<'a>(node: &Node<'a>, conduit: Option<Conduit>) -> Described<'a> {
    let data = node.data();
    let shape = shape(node.role());
    let mut said = Said {
        attributes: Vec::new(),
    };
    // A page the app shows in an element of its own, which says its name itself.
    if let Some(frame) = owned(node) {
        said.set("aria-owns", frame);
        if data.supports_action(Action::Focus) {
            said.set("tabindex", "-1");
        }
        return Described {
            tag: Tag::Block,
            attributes: said.attributes,
            text: Cow::Borrowed(""),
            value: None,
        };
    }
    let empty = !node
        .child_ids()
        .next()
        .is_some_and(|_| holds_elements(node));
    // A window's name is the page's title.
    let label = data
        .label()
        .filter(|label| !label.is_empty() && !node.is_root());
    let text_value = data.value().filter(|value| !value.is_empty());

    let mut text = Cow::Borrowed("");
    let mut value = None;
    let mut tag = Tag::Block;
    let mut name = None;
    // What is said of it besides its name, where its role has no place for a value.
    let mut aside = None;
    let role = match shape {
        Shape::Run => None,
        Shape::Words(role) => {
            if empty || label.is_none() {
                text = text_value.or(label).map_or(text, Cow::Borrowed);
                role
            } else {
                // Only a group of its own can be named where its role cannot.
                name = label;
                aside = text_value;
                Some("group")
            }
        }
        Shape::Contents(role) => {
            if empty {
                text = label.or(text_value).map_or(text, Cow::Borrowed);
                aside = text_value.filter(|_| label.is_some());
            } else {
                name = label;
                aside = text_value;
                // Screen readers say an article's name of one moved to, and not while reading
                // through a page, where a message's is who wrote it.
                if role == "article" {
                    text = label.map_or(text, Cow::Borrowed);
                }
            }
            Some(role)
        }
        Shape::Labelled("combobox") => {
            name = label;
            // What is chosen is what the control holds.
            if empty {
                text = text_value.map_or(text, Cow::Borrowed);
            }
            Some("combobox")
        }
        Shape::Labelled(role) => {
            name = label;
            if !ranged(role) {
                aside = text_value;
            }
            // One with no name says nothing but that it is there.
            let named = label.is_some() || !data.labelled_by().is_empty();
            (role != "group" || named).then_some(role)
        }
        Shape::Field(kind) => {
            tag = match conduit {
                Some(Conduit::Lines) => Tag::Lines,
                Some(Conduit::Line | Conduit::Secret) | None => Tag::Input,
            };
            name = label;
            if tag == Tag::Input {
                // A field that stands for one takes text of any kind: a browser withholds the
                // caret of an address or a telephone field.
                let kind = match conduit {
                    Some(Conduit::Secret) => "password",
                    Some(_) => "text",
                    None => kind,
                };
                said.set("type", kind);
            }
            if conduit.is_none() && kind != "password" {
                value = Some(Cow::Owned(node.value().unwrap_or_default()));
            }
            // One a list of suggestions belongs to.
            (tag == Tag::Input && kind != "password" && data.is_expanded().is_some())
                .then_some("combobox")
        }
        Shape::ComboField => {
            tag = Tag::Input;
            name = label;
            said.set("type", "text");
            if conduit.is_none() {
                value = Some(Cow::Owned(node.value().unwrap_or_default()));
            }
            Some("combobox")
        }
        Shape::Lines => {
            tag = Tag::Lines;
            name = label;
            if conduit.is_none() {
                value = Some(Cow::Owned(node.value().unwrap_or_default()));
            }
            None
        }
        Shape::Slider => {
            tag = Tag::Input;
            name = label;
            said.set("type", "range");
            value = data.numeric_value().map(|value| number(value).into());
            None
        }
    };

    // ARIA has no checked state on a menu's plain item, so one that is an option is the item that
    // has one.
    let role = match role {
        Some("menuitem") if data.toggled().is_some() => Some("menuitemcheckbox"),
        role => role,
    };
    if let Some(role) = role {
        said.set("role", role);
    }
    if let Some(name) = name {
        said.set("aria-label", name);
    }
    said.relations("aria-labelledby", data.labelled_by());
    said.relations("aria-describedby", data.described_by());
    let described = [data.description(), aside, data.state_description()]
        .into_iter()
        .flatten()
        .filter(|words| !words.is_empty())
        .collect::<Vec<_>>();
    if let [only] = described[..] {
        said.set("aria-description", only);
    } else if !described.is_empty() {
        said.set("aria-description", described.join(", "));
    }
    states(node, role, tag, &mut said);
    ranges(node, role, shape, &mut said);
    places(node, role, &mut said);

    if let Some(language) = data.language() {
        said.set("lang", language);
    }
    if let Some(direction) = data.text_direction() {
        said.set(
            "dir",
            match direction {
                TextDirection::RightToLeft => "rtl",
                TextDirection::LeftToRight
                | TextDirection::TopToBottom
                | TextDirection::BottomToTop => "ltr",
            },
        );
    }
    if conduit.is_none() && data.supports_action(Action::Focus) {
        said.set("tabindex", "-1");
    }
    Described {
        tag,
        attributes: said.attributes,
        text,
        value,
    }
}

struct Said<'a> {
    attributes: Vec<(&'static str, Cow<'a, str>)>,
}

impl<'a> Said<'a> {
    fn set(&mut self, name: &'static str, value: impl Into<Cow<'a, str>>) {
        self.attributes.push((name, value.into()));
    }

    fn set_when(&mut self, name: &'static str, is: bool) {
        if is {
            self.set(name, "true");
        }
    }

    fn set_bool(&mut self, name: &'static str, is: Option<bool>) {
        if let Some(is) = is {
            self.set(name, if is { "true" } else { "false" });
        }
    }

    fn count(&mut self, name: &'static str, count: Option<usize>) {
        if let Some(count) = count {
            self.set(name, count.to_string());
        }
    }

    fn relations(&mut self, name: &'static str, to: &[accesskit::NodeId]) {
        if !to.is_empty() {
            let ids: Vec<_> = to.iter().copied().map(element_id).collect();
            self.set(name, ids.join(" "));
        }
    }
}

/// What state a node is in. ARIA has each state only on the roles it means something of, so the
/// role decides which says it.
fn states<'a>(node: &Node<'a>, role: Option<&'static str>, tag: Tag, said: &mut Said<'a>) {
    let data = node.data();
    let native = tag != Tag::Block;
    let role_name = role.unwrap_or_default();
    if data.is_hidden() {
        said.set("aria-hidden", "true");
    }
    if data.is_disabled() {
        said.set("aria-disabled", "true");
    }
    if let Some(toggled) = data.toggled() {
        let toggled = match toggled {
            Toggled::True => "true",
            Toggled::False => "false",
            Toggled::Mixed => "mixed",
        };
        said.set(
            if checkable(role_name) {
                "aria-checked"
            } else {
                "aria-pressed"
            },
            toggled,
        );
    }
    match (data.is_selected(), role_name) {
        (
            selected @ Some(_),
            "option" | "tab" | "row" | "gridcell" | "rowheader" | "columnheader" | "treeitem",
        ) => said.set_bool("aria-selected", selected),
        (selected @ Some(_), "radio" | "menuitemradio") if data.toggled().is_none() => {
            said.set_bool("aria-checked", selected);
        }
        // A radio with a state of its own has said it.
        (Some(_), "radio" | "menuitemradio") | (Some(false) | None, _) => {}
        (Some(true), _) if data.aria_current().is_none() => said.set("aria-current", "true"),
        (Some(true), _) => {}
    }
    // Required of a radio or a checkbox, which says nothing else of being off.
    if checkable(role_name) && data.toggled().is_none() && data.is_selected().is_none() {
        said.set("aria-checked", "false");
    }
    if let Some(current) = data.aria_current() {
        said.set(
            "aria-current",
            match current {
                AriaCurrent::False => "false",
                AriaCurrent::True => "true",
                AriaCurrent::Page => "page",
                AriaCurrent::Step => "step",
                AriaCurrent::Location => "location",
                AriaCurrent::Date => "date",
                AriaCurrent::Time => "time",
            },
        );
    }
    if expandable(role_name) {
        let expanded = data.is_expanded();
        // Required of a combobox.
        said.set_bool(
            "aria-expanded",
            expanded.or((role_name == "combobox").then_some(false)),
        );
    }
    if let Some(popup) = data.has_popup() {
        said.set(
            "aria-haspopup",
            match popup {
                HasPopup::Menu => "menu",
                HasPopup::Listbox => "listbox",
                HasPopup::Tree => "tree",
                HasPopup::Grid => "grid",
                HasPopup::Dialog => "dialog",
            },
        );
    }
    if data.is_read_only() {
        said.set(if native { "readonly" } else { "aria-readonly" }, "true");
    }
    said.set_when("aria-required", data.is_required());
    if let Some(invalid) = data.invalid() {
        said.set(
            "aria-invalid",
            match invalid {
                Invalid::True => "true",
                Invalid::Grammar => "grammar",
                Invalid::Spelling => "spelling",
            },
        );
    }
    if let Some(placeholder) = data.placeholder() {
        said.set(
            if native {
                "placeholder"
            } else {
                "aria-placeholder"
            },
            placeholder,
        );
    }
    if let Some(completes) = data.auto_complete() {
        said.set(
            "aria-autocomplete",
            match completes {
                AutoComplete::Inline => "inline",
                AutoComplete::List => "list",
                AutoComplete::Both => "both",
            },
        );
    }
    said.set_when("aria-modal", data.is_modal());
    said.set_when("aria-busy", data.is_busy());
    said.set_when("aria-multiselectable", data.is_multiselectable());
    if let Some(live) = data.live() {
        said.set(
            "aria-live",
            match live {
                Live::Off => "off",
                Live::Polite => "polite",
                Live::Assertive => "assertive",
            },
        );
    }
    said.set_when("aria-atomic", data.is_live_atomic());
    if let Some(keys) = data.keyboard_shortcut() {
        said.set("aria-keyshortcuts", keys);
    }
    if let Some(description) = data.role_description() {
        said.set("aria-roledescription", description);
    }
    if let Some(descendant) = data.active_descendant() {
        said.set("aria-activedescendant", element_id(descendant));
    }
    said.relations("aria-controls", data.controls());
    said.relations("aria-owns", data.owns());
    said.relations("aria-details", data.details());
    if let Some(message) = data.error_message() {
        said.set("aria-errormessage", element_id(message));
    }
}

/// The value of a control that has one along a range.
fn ranges<'a>(node: &Node<'a>, role: Option<&'static str>, shape: Shape, said: &mut Said<'a>) {
    let data = node.data();
    let slider = shape == Shape::Slider;
    if !slider && !role.is_some_and(ranged) {
        return;
    }
    for (name, native, value) in [
        ("aria-valuemin", "min", data.min_numeric_value()),
        ("aria-valuemax", "max", data.max_numeric_value()),
    ] {
        if let Some(value) = value {
            said.set(if slider { native } else { name }, number(value));
        }
    }
    if slider {
        // Any value the app sets is one the element takes; a step of its own would round it.
        said.set("step", "any");
    } else if let Some(value) = data.numeric_value() {
        said.set("aria-valuenow", number(value));
    }
    if let Some(words) = data.value() {
        said.set("aria-valuetext", words);
    }
    if let Some(orientation) = data.orientation() {
        said.set("aria-orientation", oriented(orientation));
    }
}

/// Where a node stands among others: its level, its place in a set, and its cell in a table.
fn places<'a>(node: &Node<'a>, role: Option<&'static str>, said: &mut Said<'a>) {
    let data = node.data();
    let role = role.unwrap_or_default();
    if let Some(level) = data.level() {
        said.set("aria-level", level.to_string());
    } else if role == "heading" {
        // Required of a heading, and what a browser takes one without it for.
        said.set("aria-level", "2");
    }
    if placed_in_set(role)
        && let Some(position) = data.position_in_set()
    {
        // AccessKit counts from nothing, ARIA from one.
        said.set("aria-posinset", (position + 1).to_string());
        // AccessKit has the size on the set, ARIA on each thing in it.
        let size = data
            .size_of_set()
            .or_else(|| node.parent().and_then(|set| set.size_of_set()));
        said.count("aria-setsize", size);
    }
    if !ranged(role)
        && let Some(orientation) = data.orientation()
    {
        said.set("aria-orientation", oriented(orientation));
    }
    if let Some(sorted) = data.sort_direction() {
        said.set(
            "aria-sort",
            match sorted {
                SortDirection::Ascending => "ascending",
                SortDirection::Descending => "descending",
                SortDirection::Other => "other",
            },
        );
    }
    said.count("aria-rowcount", data.row_count());
    said.count("aria-colcount", data.column_count());
    // Counted from nothing too.
    said.count("aria-rowindex", data.row_index().map(|index| index + 1));
    said.count("aria-colindex", data.column_index().map(|index| index + 1));
    said.count("aria-rowspan", data.row_span());
    said.count("aria-colspan", data.column_span());
}

/// The roles ARIA counts in a set, which screen readers say the place of.
fn placed_in_set(role: &str) -> bool {
    matches!(
        role,
        "article"
            | "comment"
            | "listitem"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "option"
            | "radio"
            | "row"
            | "tab"
            | "treeitem"
    )
}

fn oriented(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Horizontal => "horizontal",
        Orientation::Vertical => "vertical",
    }
}

/// The roles with a value along a range, which `aria-valuetext` puts into words.
fn ranged(role: &str) -> bool {
    matches!(
        role,
        "meter" | "progressbar" | "scrollbar" | "separator" | "spinbutton"
    )
}

/// The roles that are on or off as `aria-checked`, where a button is pressed.
fn checkable(role: &str) -> bool {
    matches!(
        role,
        "checkbox" | "radio" | "switch" | "menuitemcheckbox" | "menuitemradio"
    )
}

/// The roles ARIA lets say whether what they open is open.
fn expandable(role: &str) -> bool {
    matches!(
        role,
        "application"
            | "button"
            | "checkbox"
            | "combobox"
            | "gridcell"
            | "link"
            | "listbox"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "row"
            | "rowheader"
            | "columnheader"
            | "switch"
            | "tab"
            | "treeitem"
    )
}

fn number(value: f64) -> String {
    value.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{NodeId, Tree as TreeInfo, TreeId, TreeUpdate};
    use accesskit_consumer::Tree;

    const ROOT: NodeId = NodeId(0);

    /// The roles WAI-ARIA 1.3, DPUB-ARIA, and Graphics-ARIA define, of those a node may become: a
    /// role no browser knows would be read as none at all.
    const KNOWN: &[&str] = &[
        "alert",
        "alertdialog",
        "application",
        "article",
        "banner",
        "blockquote",
        "button",
        "caption",
        "cell",
        "checkbox",
        "code",
        "columnheader",
        "combobox",
        "comment",
        "complementary",
        "contentinfo",
        "definition",
        "deletion",
        "dialog",
        "document",
        "emphasis",
        "feed",
        "figure",
        "form",
        "graphics-document",
        "graphics-object",
        "graphics-symbol",
        "grid",
        "gridcell",
        "group",
        "heading",
        "img",
        "insertion",
        "link",
        "list",
        "listbox",
        "listitem",
        "log",
        "main",
        "mark",
        "marquee",
        "math",
        "menu",
        "menubar",
        "menuitem",
        "menuitemcheckbox",
        "menuitemradio",
        "meter",
        "navigation",
        "note",
        "option",
        "paragraph",
        "progressbar",
        "radio",
        "radiogroup",
        "region",
        "row",
        "rowgroup",
        "rowheader",
        "scrollbar",
        "search",
        "separator",
        "spinbutton",
        "status",
        "strong",
        "suggestion",
        "switch",
        "tab",
        "table",
        "tablist",
        "tabpanel",
        "term",
        "time",
        "timer",
        "toolbar",
        "tooltip",
        "tree",
        "treegrid",
        "treeitem",
    ];

    fn every_role() -> impl Iterator<Item = Role> {
        (0..=u8::MAX).map_while(Role::n)
    }

    /// A window holding `nodes`, the first of them its only child.
    fn tree(nodes: Vec<(NodeId, accesskit::Node)>) -> Tree {
        let mut root = accesskit::Node::new(Role::Window);
        root.set_label("Aspen");
        root.set_children([nodes[0].0]);
        let nodes = std::iter::once((ROOT, root)).chain(nodes).collect();
        Tree::new(
            TreeUpdate {
                nodes,
                tree: Some(TreeInfo::new(ROOT)),
                tree_id: TreeId::ROOT,
                focus: ROOT,
            },
            true,
        )
    }

    /// What `node` is described as, holding a label of its own where `holding`.
    fn described(
        mut node: accesskit::Node,
        holding: bool,
        conduit: Option<Conduit>,
        check: impl FnOnce(Described<'_>),
    ) {
        let mut nodes = Vec::new();
        if holding {
            node.set_children([NodeId(2)]);
            let mut held = accesskit::Node::new(Role::Label);
            held.set_value("held");
            nodes.push((NodeId(2), held));
        }
        nodes.insert(0, (NodeId(1), node));
        let tree = tree(nodes);
        let node = tree
            .state()
            .node_by_tree_local_id(NodeId(1), TreeId::ROOT)
            .expect("the node is in its tree");
        check(describe(&node, conduit));
    }

    fn named(role: Role) -> accesskit::Node {
        let mut node = accesskit::Node::new(role);
        node.set_label("its name");
        node
    }

    #[test]
    fn every_role_is_one_browsers_know_and_says_its_name_once() {
        assert!(every_role().count() > 150, "the roles are all gone through");
        for role in every_role() {
            for holding in [false, true] {
                described(named(role), holding, None, |said| {
                    if shape(role) == Shape::Run {
                        return;
                    }
                    let given = said.attribute("role");
                    if let Some(given) = given {
                        let known = KNOWN.contains(&given) || given.starts_with("doc-");
                        assert!(known, "{role:?} is {given:?}, which is no role");
                    }
                    let laid_over = said.attribute("aria-label") == Some("its name");
                    let written = said.text == "its name";
                    assert!(
                        laid_over != written || (role == Role::Article && holding),
                        "{role:?} (holding: {holding}) says its name as words: {written}, and \
                         over them: {laid_over}"
                    );
                    // ARIA lets no element without a role of its own be named.
                    assert!(
                        !laid_over || given.is_some() || said.tag != Tag::Block,
                        "{role:?} is named with no role"
                    );
                });
            }
        }
    }

    #[test]
    fn a_name_with_nothing_in_it_is_the_words_a_live_region_is_heard_by() {
        for role in [
            Role::Alert,
            Role::Status,
            Role::Log,
            Role::Button,
            Role::Heading,
        ] {
            described(named(role), false, None, |said| {
                assert_eq!(said.text, "its name", "{role:?}");
            });
            described(named(role), true, None, |said| {
                assert_eq!(said.attribute("aria-label"), Some("its name"), "{role:?}");
                assert_eq!(said.text, "", "{role:?}");
            });
        }
    }

    #[test]
    fn a_group_nobody_named_is_not_said() {
        described(accesskit::Node::new(Role::Group), true, None, |said| {
            assert_eq!(said.attribute("role"), None);
        });
    }

    #[test]
    fn a_page_shown_in_an_element_of_its_own_is_that_element_where_it_is_read() {
        let mut page = named(Role::Iframe);
        page.set_author_id("embed-1".to_owned());
        described(page, false, None, |said| {
            assert_eq!(said.attribute("aria-owns"), Some("embed-1"));
            // Its name is the element's, which would otherwise be read twice.
            assert_eq!(said.attribute("aria-label"), None);
            assert_eq!(said.text, "");
        });
        described(named(Role::Iframe), false, None, |said| {
            assert_eq!(said.attribute("aria-owns"), None);
            assert_eq!(said.attribute("role"), Some("group"));
        });
    }

    #[test]
    fn a_position_is_counted_from_one_with_the_size_its_set_has() {
        let mut list = named(Role::List);
        list.set_size_of_set(3);
        list.set_children([NodeId(2)]);
        let mut item = named(Role::ListItem);
        item.set_position_in_set(2);
        let tree = tree(vec![(NodeId(1), list), (NodeId(2), item)]);
        let item = tree
            .state()
            .node_by_tree_local_id(NodeId(2), TreeId::ROOT)
            .expect("the item is in its tree");
        let said = describe(&item, None);
        assert_eq!(said.attribute("aria-posinset"), Some("3"));
        assert_eq!(said.attribute("aria-setsize"), Some("3"));
    }

    #[test]
    fn a_state_is_said_as_its_role_says_it() {
        let toggled = |role| {
            let mut node = named(role);
            node.set_toggled(Toggled::True);
            node
        };
        described(toggled(Role::Button), false, None, |said| {
            assert_eq!(said.attribute("aria-pressed"), Some("true"));
        });
        described(toggled(Role::Switch), false, None, |said| {
            assert_eq!(said.attribute("aria-checked"), Some("true"));
            assert_eq!(said.attribute("aria-pressed"), None);
        });
        described(toggled(Role::MenuItem), false, None, |said| {
            assert_eq!(said.attribute("role"), Some("menuitemcheckbox"));
            assert_eq!(said.attribute("aria-checked"), Some("true"));
            assert_eq!(said.attribute("aria-pressed"), None);
        });
        described(named(Role::MenuItem), false, None, |said| {
            assert_eq!(said.attribute("role"), Some("menuitem"));
        });
        let selected = |role| {
            let mut node = named(role);
            node.set_selected(true);
            node
        };
        described(selected(Role::Tab), false, None, |said| {
            assert_eq!(said.attribute("aria-selected"), Some("true"));
        });
        // ARIA has no selected list item: it is the one that is current.
        described(selected(Role::ListItem), false, None, |said| {
            assert_eq!(said.attribute("aria-selected"), None);
            assert_eq!(said.attribute("aria-current"), Some("true"));
        });
    }

    #[test]
    fn a_field_gives_its_text_and_a_password_never_does() {
        let holding = |role| {
            let mut field = named(role);
            field.set_value("typed");
            field
        };
        described(holding(Role::TextInput), false, None, |said| {
            assert_eq!(said.tag, Tag::Input);
            assert_eq!(said.value.as_deref(), Some("typed"));
            assert_eq!(said.attribute("aria-label"), Some("its name"));
        });
        described(holding(Role::MultilineTextInput), false, None, |said| {
            assert_eq!(said.tag, Tag::Lines);
            assert_eq!(said.value.as_deref(), Some("typed"));
        });
        for conduit in [None, Some(Conduit::Secret)] {
            described(holding(Role::PasswordInput), false, conduit, |said| {
                assert_eq!(said.attribute("type"), Some("password"));
                assert_eq!(said.value, None);
                assert!(
                    said.attributes.iter().all(|(_, value)| value != "typed"),
                    "a password is said: {said:?}"
                );
            });
        }
    }

    #[test]
    fn every_text_field_is_typed_through_a_conduit_and_nothing_else_is() {
        for role in every_role() {
            let typed = matches!(
                shape(role),
                Shape::Field(_) | Shape::Lines | Shape::ComboField
            );
            assert_eq!(conduit(role).is_some(), typed, "{role:?}");
        }
        assert_eq!(conduit(Role::PasswordInput), Some(Conduit::Secret));
        assert_eq!(conduit(Role::MultilineTextInput), Some(Conduit::Lines));
    }

    #[test]
    fn a_paragraph_is_read_through_its_links_and_not_through_a_list_in_it() {
        assert!(flows(Role::Paragraph, Role::Label));
        assert!(flows(Role::Paragraph, Role::Link));
        assert!(flows(Role::Heading, Role::Label));
        assert!(!flows(Role::Paragraph, Role::List));
        assert!(!flows(Role::Group, Role::Label));
    }
}
