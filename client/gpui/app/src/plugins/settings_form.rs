//! A plugin's settings as a form drawn from the fields it declares (`SettingsForm.tsx`), with no
//! code of the plugin's: each labelled from its catalogue, of the kind its type says. A role or
//! channel field offers the community's own, and shows only in a community's settings. A secret
//! is never shown: typing a new one replaces it, a field left empty leaves it as it is, and one
//! that may be left unset has a control to clear it. A field of a kind this build does not know is
//! named, with that this version cannot change it. Saving sends only what changed
//! (`aspen_client_core::plugins::settings::Form`), so that field's value stays as it is.

use crate::announce::announce;
use crate::composer::describe::keep_within;
use crate::edit_profile::within;
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::manage::{failed, hint, labelled};
use crate::named_menu::NamedDropdownMenu as _;
use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_api::PluginInfo;
use aspen_client_core::i18n::tr;
use aspen_client_core::net::Error;
use aspen_client_core::plugins::plugin_key;
use aspen_client_core::plugins::settings::{
    Draft, Field, Form, Kind, clearable, lines_draft, text_draft,
};
use aspen_client_core::sync::Sync;
use aspen_wire::CommunityId;
use aspen_wire::channel::ChannelType;
use aspen_wire::plugin::settings::SettingField;
use futures::future::LocalBoxFuture;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{Disableable as _, Icon as KitIcon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Map, Number, Value};
use std::collections::HashMap;
use std::rc::Rc;

/// The most characters a line of text holds when its field names no limit, as the server keeps
/// it to.
const TEXT_CHARS: u32 = 1_000;

/// Saves a patch of the settings: the plugin's own, or its settings in a community.
pub type OnSave = Rc<dyn Fn(Map<String, Value>) -> LocalBoxFuture<'static, Result<(), Error>>>;

/// Where a field's text is typed.
enum Typed {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

pub struct SettingsForm {
    sync: Sync,
    /// What each element's id begins with.
    id: SharedString,
    plugin: PluginInfo,
    fields: Vec<SettingField>,
    /// The settings as last read, without their secrets.
    values: Map<String, Value>,
    /// The secrets that have a value kept, by field.
    secrets_set: Vec<String>,
    /// The community whose roles and channels the form offers; `None` for the deployment's.
    community: Option<CommunityId>,
    form: Form,
    typed: HashMap<String, Typed>,
    pending: bool,
    error: Option<String>,
    /// Whether the last save worked, said until something changes.
    saved: bool,
    on_save: OnSave,
    _typing: Vec<Subscription>,
}

impl crate::unsaved::Unsaved for SettingsForm {
    fn unsaved(&self, _: &App) -> bool {
        !self.changed().is_empty()
    }
}

/// The text a draft shows in a field typed into.
fn shown(draft: &Draft) -> String {
    match draft {
        Draft::Nothing | Draft::Flag(_) => String::new(),
        Draft::Text(text) => text.clone(),
        Draft::Number(number) => number.to_string(),
        Draft::List(lines) => lines.join("\n"),
    }
}

/// The fields of `fields` the form draws: those naming a community's roles or channels only in
/// a community's settings.
fn usable(fields: &[SettingField], in_community: bool) -> Vec<Field<'_>> {
    fields
        .iter()
        .map(Field::of)
        .filter(|field| in_community || !field.of_community())
        .collect()
}

/// An integer as far as it is typed: an optional minus and digits, anything else dropped.
fn integer_typed(text: &str) -> String {
    text.chars()
        .enumerate()
        .filter(|(at, c)| c.is_ascii_digit() || (*at == 0 && *c == '-'))
        .map(|(_, c)| c)
        .collect()
}

impl SettingsForm {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sync: Sync,
        id: impl Into<SharedString>,
        plugin: PluginInfo,
        fields: Vec<SettingField>,
        values: Map<String, Value>,
        secrets_set: Vec<String>,
        community: Option<CommunityId>,
        on_save: OnSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut form = SettingsForm {
            sync,
            id: id.into(),
            plugin,
            fields,
            values,
            secrets_set,
            community,
            form: Form::default(),
            typed: HashMap::new(),
            pending: false,
            error: None,
            saved: false,
            on_save,
            _typing: Vec::new(),
        };
        form.start(window, cx);
        form
    }

    fn fields(&self) -> Vec<Field<'_>> {
        usable(&self.fields, self.community.is_some())
    }

    fn changed(&self) -> Vec<Field<'_>> {
        self.form.changed(&self.fields(), &self.values)
    }

    /// Makes the form and its fields from the settings as read.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = Form::new(&self.fields(), &self.values);
        let mut typed = HashMap::new();
        let mut typing = Vec::new();
        for field in self.fields() {
            let name = field.name.to_owned();
            let value = shown(self.form.draft(field.name));
            match field.kind {
                Kind::Integer { .. } | Kind::Text { .. } => {
                    let secret = field.secret;
                    let input = cx.new(|cx| {
                        let mut input = InputState::new(window, cx).masked(secret);
                        input.set_value(value, window, cx);
                        input
                    });
                    typing.push(cx.subscribe_in(&input, window, {
                        let name = name.clone();
                        move |form, input, event, window, cx| {
                            if matches!(event, InputEvent::Change) {
                                form.typed_line(&name, input, window, cx);
                            }
                        }
                    }));
                    typed.insert(name, Typed::Line(input));
                }
                Kind::LongText { .. } | Kind::TextList { .. } => {
                    let input = cx.new(|cx| {
                        let mut input = TextareaState::new(window, cx).auto_grow(4, 10);
                        input.set_value(value, window, cx);
                        input
                    });
                    typing.push(cx.subscribe_in(&input, window, {
                        let name = name.clone();
                        move |form, input, event, window, cx| {
                            if matches!(event, InputEvent::Change) {
                                form.typed_lines(&name, input, window, cx);
                            }
                        }
                    }));
                    typed.insert(name, Typed::Lines(input));
                }
                Kind::Boolean
                | Kind::Choice { .. }
                | Kind::Role
                | Kind::RoleList { .. }
                | Kind::Channel
                | Kind::ChannelList { .. }
                | Kind::Unrecognized => {}
            }
        }
        self.typed = typed;
        self._typing = typing;
        self.placeholders(window, cx);
    }

    /// Says in each secret's empty field whether a value is kept, and whether it is to be
    /// cleared.
    fn placeholders(&self, window: &mut Window, cx: &mut Context<Self>) {
        for field in self.fields().iter().filter(|field| field.secret) {
            let Some(Typed::Line(input)) = self.typed.get(field.name) else {
                continue;
            };
            let set = self.secrets_set.iter().any(|set| set == field.name);
            let placeholder = match (set, self.form.clearing(field.name)) {
                (false, _) => String::new(),
                (true, true) => tr::plugins::secret_clearing(),
                (true, false) => tr::plugins::secret_set(),
            };
            input.update(cx, |input, cx| {
                input.set_placeholder(placeholder, window, cx)
            });
        }
    }

    /// Follows the settings as read again: the form starts over from them once they differ
    /// from those it was made from, as the TypeScript form, keyed by its values, does.
    pub fn follow(
        &mut self,
        values: &Map<String, Value>,
        secrets_set: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.values == *values && self.secrets_set == secrets_set {
            return;
        }
        self.values = values.clone();
        self.secrets_set = secrets_set.to_vec();
        self.start(window, cx);
        cx.notify();
    }

    pub(super) fn set(&mut self, name: &str, draft: Draft, cx: &mut Context<Self>) {
        self.saved = false;
        self.form.set(name, draft);
        cx.notify();
    }

    fn typed_line(
        &mut self,
        name: &str,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.fields().into_iter().find(|field| field.name == name) else {
            return;
        };
        let text = input.read(cx).value().to_string();
        let draft = match field.kind {
            Kind::Integer { min, max } => {
                let kept = integer_typed(&text);
                if kept != text {
                    input.update(cx, |input, cx| input.set_value(kept.clone(), window, cx));
                }
                match kept.parse::<i64>() {
                    Ok(number) => Draft::Number(Number::from(
                        number
                            .max(min.unwrap_or(i64::MIN))
                            .min(max.unwrap_or(i64::MAX)),
                    )),
                    Err(_) => Draft::Nothing,
                }
            }
            Kind::Text { max_length } => {
                let max = max_length.unwrap_or(TEXT_CHARS);
                let text = match within(&text, Some(max)) {
                    Some(cut) => {
                        input.update(cx, |input, cx| input.set_value(cut.clone(), window, cx));
                        cut
                    }
                    None => text,
                };
                text_draft(&text)
            }
            _ => return,
        };
        let secret = field.secret;
        self.set(name, draft, cx);
        if secret {
            self.placeholders(window, cx);
        }
    }

    fn typed_lines(
        &mut self,
        name: &str,
        input: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.fields().into_iter().find(|field| field.name == name) else {
            return;
        };
        if let Kind::LongText { max_length } = field.kind {
            let max = max_length.and_then(|max| usize::try_from(max).ok());
            keep_within(input, max, window, cx);
        }
        let draft = lines_draft(&field, &input.read(cx).value());
        self.set(name, draft, cx);
    }

    fn set_clear(&mut self, name: &str, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.saved = false;
        self.form.set_clear(name, clear);
        if clear && let Some(Typed::Line(input)) = self.typed.get(name) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.placeholders(window, cx);
        cx.notify();
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.changed();
        if self.pending || changed.is_empty() {
            return;
        }
        let patch = self.form.patch(&changed);
        self.pending = true;
        self.error = None;
        let saving = (self.on_save)(patch);
        cx.spawn_in(window, async move |form, cx| {
            let done = saving.await;
            let _ = form.update_in(cx, |form, window, cx| {
                form.pending = false;
                match done {
                    Ok(()) => {
                        let fields = usable(&form.fields, form.community.is_some());
                        form.form.saved(&fields);
                        let secrets: Vec<String> = fields
                            .iter()
                            .filter(|field| field.secret)
                            .map(|field| field.name.to_owned())
                            .collect();
                        for name in secrets {
                            if let Some(Typed::Line(input)) = form.typed.get(&name) {
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        }
                        form.saved = true;
                        announce(tr::plugins::saved(), cx);
                    }
                    Err(error) => {
                        form.error = Some(failure_text(&error, form.sync.client().base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn field_id(&self, name: &str, part: &str) -> SharedString {
        SharedString::from(format!("{}-{name}-{part}", self.id))
    }

    fn field(&self, field: &Field, cx: &mut Context<Self>) -> Option<AnyElement> {
        let label = plugin_key(&self.plugin, field.label);
        let description = field
            .description
            .map(|description| plugin_key(&self.plugin, description));
        let help = |cx: &App| description.clone().map(|text| hint(text, cx).text_xs());
        let name = field.name.to_owned();
        let drawn = match field.kind {
            Kind::Boolean => {
                let checked = matches!(self.form.draft(field.name), Draft::Flag(true));
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new(self.field_id(field.name, "check"))
                            .label(label)
                            .checked(checked)
                            .on_click(cx.listener(move |form, checked: &bool, _, cx| {
                                form.set(&name, Draft::Flag(*checked), cx)
                            })),
                    )
                    .children(help(cx).map(|help| help.ps(px(24.), cx)))
            }
            Kind::Integer { .. } => {
                let Some(Typed::Line(input)) = self.typed.get(field.name) else {
                    return None;
                };
                labelled(
                    label.clone().into(),
                    div().max_w(px(192.)).child(
                        Input::new(input)
                            .id(self.field_id(field.name, "input"))
                            .aria_label(label),
                    ),
                )
                .children(help(cx))
            }
            Kind::Text { .. } => {
                let Some(Typed::Line(input)) = self.typed.get(field.name) else {
                    return None;
                };
                let secret_set = self.secrets_set.iter().any(|set| set == field.name);
                let clearing = self.form.clearing(field.name);
                let clear = clearable(field, secret_set).then(|| {
                    let name = name.clone();
                    Button::new(self.field_id(field.name, "clear"))
                        .outline()
                        .small()
                        .label(tr::plugins::clear_secret())
                        .accessibility_label(tr::plugins::clear_secret_of(&label))
                        .toggled(clearing)
                        .when(clearing, |button| button.danger())
                        .on_click(cx.listener(move |form, _, window, cx| {
                            form.set_clear(&name, !clearing, window, cx)
                        }))
                });
                labelled(
                    label.clone().into(),
                    Input::new(input)
                        .id(self.field_id(field.name, "input"))
                        .aria_label(label),
                )
                .children(help(cx))
                .children(clear.map(|clear| h_flex().child(clear)))
            }
            Kind::LongText { .. } | Kind::TextList { .. } => {
                let Some(Typed::Lines(input)) = self.typed.get(field.name) else {
                    return None;
                };
                let list = matches!(field.kind, Kind::TextList { .. });
                let help =
                    help(cx).or_else(|| list.then(|| hint(tr::plugins::list_hint(), cx).text_xs()));
                labelled(label.clone().into(), Textarea::new(input).aria_label(label))
                    .children(help)
            }
            Kind::Choice { options } => {
                let options: Vec<(String, String)> = options
                    .iter()
                    .map(|option| {
                        (
                            option.value.clone(),
                            plugin_key(&self.plugin, &option.label),
                        )
                    })
                    .collect();
                self.one_of(field.name, label, help(cx), options, cx)
            }
            Kind::Role | Kind::Channel => {
                let options = self.of_community(field)?;
                self.one_of(field.name, label, help(cx), options, cx)
            }
            Kind::RoleList { .. } | Kind::ChannelList { .. } => {
                let options = self.of_community(field)?;
                let chosen = match self.form.draft(field.name) {
                    Draft::List(chosen) => chosen.clone(),
                    _ => Vec::new(),
                };
                let boxes = options.iter().enumerate().map(|(at, (id, option))| {
                    let (name, id, every) = (name.clone(), id.clone(), options.clone());
                    let chosen = chosen.clone();
                    Checkbox::new(SharedString::from(format!(
                        "{}-{at}",
                        self.field_id(field.name, "option")
                    )))
                    .label(option.clone())
                    .checked(chosen.contains(&id))
                    .on_click(cx.listener(
                        move |form, checked: &bool, _, cx| {
                            let picked: Vec<String> = every
                                .iter()
                                .map(|(each, _)| each)
                                .filter(|each| {
                                    if **each == id {
                                        *checked
                                    } else {
                                        chosen.contains(each)
                                    }
                                })
                                .cloned()
                                .collect();
                            form.set(&name, Draft::List(picked), cx)
                        },
                    ))
                });
                return Some(
                    v_flex()
                        .id(self.field_id(field.name, "group"))
                        .role(Role::Group)
                        .aria_label(label.clone())
                        .gap_2()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
                        .children(help(cx))
                        .child(h_flex().flex_wrap().gap_x_4().gap_y_2().children(boxes))
                        .test_support()
                        .into_any_element(),
                );
            }
            Kind::Unrecognized => {
                return Some(
                    v_flex()
                        .id(self.field_id(field.name, "unknown"))
                        .role(Role::Group)
                        .aria_label(label.clone())
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
                        .children(help(cx))
                        .child(
                            spoken::said(
                                self.field_id(field.name, "unknown-why"),
                                tr::plugins::unknown_setting(),
                            )
                            .text_xs()
                            .text_color(cx.tokens().ink_muted)
                            .test_support(),
                        )
                        .test_support()
                        .into_any_element(),
                );
            }
        };
        Some(drawn.into_any_element())
    }

    /// The community's roles (but everyone's and bots' own) or text channels a field offers, as
    /// ids and names; `None` outside a community. An id is the bare UUID a setting holds, not
    /// the id type's `Display`, which names its type.
    fn of_community(&self, field: &Field) -> Option<Vec<(String, String)>> {
        let community = self.community?;
        let store = self.sync.store();
        Some(match field.kind {
            Kind::Role | Kind::RoleList { .. } => store
                .roles(community)
                .into_iter()
                .filter(|role| !role.everyone && role.bot.is_none())
                .map(|role| (role.id.0.to_string(), role.name.clone()))
                .collect(),
            _ => store
                .channels(community)
                .into_iter()
                .filter(|channel| channel.ty == ChannelType::Text)
                .map(|channel| (channel.id.0.to_string(), format!("#{}", channel.name)))
                .collect(),
        })
    }

    /// One of `options` (ids and names), or none, chosen from a menu.
    fn one_of(
        &self,
        name: &str,
        label: String,
        help: Option<Div>,
        options: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = match self.form.draft(name) {
            Draft::Text(value) => Some(value.clone()),
            _ => None,
        };
        let shown = current
            .as_ref()
            .and_then(|value| options.iter().find(|(id, _)| id == value))
            .map(|(_, option)| option.clone())
            .unwrap_or_else(tr::plugins::no_choice);
        let view = cx.entity().downgrade();
        let field = name.to_owned();
        labelled(
            label.clone().into(),
            h_flex().child(
                Button::new(self.field_id(name, "choose"))
                    .outline()
                    .label(shown.clone())
                    .icon(KitIcon::new(Icon::CaretDown).small())
                    .accessibility_label(label.clone())
                    .accessibility_description(shown)
                    .named_menu(label, move |menu, _, _| {
                        let none = {
                            let (view, field) = (view.clone(), field.clone());
                            PopupMenuItem::new(tr::plugins::no_choice())
                                .checked(current.is_none())
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |form, cx| {
                                        form.set(&field, Draft::Nothing, cx)
                                    });
                                })
                        };
                        options.iter().fold(menu.item(none), |menu, (id, option)| {
                            let (view, field, id) = (view.clone(), field.clone(), id.clone());
                            menu.item(
                                PopupMenuItem::new(option.clone())
                                    .checked(current.as_deref() == Some(id.as_str()))
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |form, cx| {
                                            form.set(&field, Draft::Text(id.clone()), cx)
                                        });
                                    }),
                            )
                        })
                    }),
            ),
        )
        .children(help)
    }
}

impl Render for SettingsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let names: Vec<String> = self
            .fields()
            .iter()
            .map(|field| field.name.to_owned())
            .collect();
        if names.is_empty() {
            return v_flex()
                .id(self.id.clone())
                .child(hint(tr::plugins::no_settings(), cx))
                .test_support()
                .into_any_element();
        }
        let drawn: Vec<AnyElement> = names
            .iter()
            .filter_map(|name| {
                let field = self
                    .fields
                    .iter()
                    .map(Field::of)
                    .find(|field| field.name == name)?;
                self.field(&field, cx)
            })
            .collect();
        let unchanged = self.changed().is_empty();
        v_flex()
            .id(self.id.clone())
            .role(Role::Form)
            .aria_label(tr::plugins::settings_heading())
            .gap_3()
            .children(drawn)
            .children(failed(
                self.field_id("form", "failed"),
                self.error.clone(),
                cx,
            ))
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new(self.field_id("form", "save"))
                            .primary()
                            .small()
                            .label(tr::plugins::save())
                            .disabled(self.pending || unchanged)
                            .on_click(cx.listener(|form, _, window, cx| form.save(window, cx))),
                    )
                    .when(self.saved && unchanged, |line| {
                        line.child(
                            spoken::said(self.field_id("form", "saved"), tr::plugins::saved())
                                .text_sm()
                                .text_color(cx.tokens().ink_muted)
                                .test_support(),
                        )
                    }),
            )
            .test_support()
            .into_any_element()
    }
}
