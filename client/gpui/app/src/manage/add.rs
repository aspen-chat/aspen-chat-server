//! Adding to a community (`AddDialog.tsx`, `CreateChannelForm.tsx`, `CreateCategoryForm.tsx`):
//! the sidebar's "Add new…" picks people, a text channel, a voice channel, or a category, offering
//! only what the caller may add, and then its form; people are added by inviting them, so that
//! choice opens the community's invites. A channel's form names it, files it under a
//! category, and sets who can use it from the start with the plain settings the access dialog
//! leads with, saying when those would shut its maker out.

use super::access::{ChoosesPreset, PresetOption, preset_choices};
use super::{failed, hint, labelled};
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::joining::invites::InviteManager;
use crate::named_menu::NamedDropdownMenu as _;
use crate::spoken;
use aspen_client_core::community_settings::{Preset, explain, preset_overrides};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::channel::ChannelType;
use aspen_wire::permissions::{Override, Permission, Permissions};
use aspen_wire::{CategoryId, ChannelId, CommunityId, RoleId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{
    ActiveTheme, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;
use indexmap::IndexSet;
use std::rc::Rc;

/// Told of a channel just made that its maker can see and read, to open it.
pub type Opened = Rc<dyn Fn(ChannelId, &mut Window, &mut App)>;

/// What the caller may add to a community: people with Create invites, channels with Manage
/// channels, categories with Manage categories.
pub fn offers(sync: &Sync, community: CommunityId) -> (bool, bool, bool) {
    sync.store()
        .access(community)
        .map(|access| {
            (
                access.has(Permissions::CREATE_INVITES),
                access.has(Permissions::MANAGE_CHANNELS),
                access.has(Permissions::MANAGE_CATEGORIES),
            )
        })
        .unwrap_or_default()
}

/// What kind of channel a `CreateChannel` form makes.
#[derive(Clone, PartialEq, Eq)]
pub enum NewChannel {
    Text,
    Voice,
    /// A kind a plugin adds, by its `Channel.plugin_type`.
    Plugin(String),
}

impl NewChannel {
    fn ty(&self) -> ChannelType {
        match self {
            NewChannel::Text => ChannelType::Text,
            NewChannel::Voice => ChannelType::Voice,
            NewChannel::Plugin(_) => ChannelType::Plugin,
        }
    }

    fn plugin_type(&self) -> Option<String> {
        match self {
            NewChannel::Plugin(kind) => Some(kind.clone()),
            NewChannel::Text | NewChannel::Voice => None,
        }
    }
}

pub struct CreateChannel {
    sync: Sync,
    community: CommunityId,
    kind: NewChannel,
    /// The category it is filed under when the form was opened from one, which hides the choice.
    fixed: bool,
    category: Option<CategoryId>,
    input: Entity<InputState>,
    preset: Preset,
    chosen: IndexSet<RoleId>,
    pending: bool,
    error: Option<String>,
    opened: Opened,
    _events: Subscription,
}

impl ChoosesPreset for CreateChannel {
    fn choice(&mut self) -> (&mut Preset, &mut IndexSet<RoleId>) {
        (&mut self.preset, &mut self.chosen)
    }
}

impl CreateChannel {
    pub fn new(
        sync: Sync,
        community: CommunityId,
        kind: NewChannel,
        category: Option<CategoryId>,
        opened: Opened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.submit(window, cx),
                // What was refused is being corrected: the refusal no longer applies.
                InputEvent::Change => form.error = None,
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        CreateChannel {
            sync,
            community,
            kind,
            fixed: category.is_some(),
            category,
            input,
            preset: Preset::Everyone,
            chosen: IndexSet::new(),
            pending: false,
            error: None,
            opened,
            _events: events,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    /// The overrides it starts with, and whether the caller may choose any: only roles ranked
    /// below the maker's highest can be given an override, everyone's among them, so a maker who
    /// outranks no role is offered no choice.
    fn overrides(&self) -> (Vec<Override>, bool, Vec<(RoleId, String)>) {
        let store = self.sync.store();
        let Some(access) = store.access(self.community) else {
            return (Vec::new(), false, Vec::new());
        };
        let roles = store.roles(self.community);
        let Some(everyone) = roles.iter().find(|role| role.everyone) else {
            return (Vec::new(), false, Vec::new());
        };
        let chooses = access.outranks(everyone.position);
        let settable = roles
            .iter()
            .rev()
            .filter(|role| !role.everyone && access.outranks(role.position))
            .map(|role| (role.id, role.name.clone()))
            .collect();
        let chosen: Vec<RoleId> = self.chosen.iter().copied().collect();
        let overrides = if chooses && self.preset != Preset::Custom {
            preset_overrides(self.preset, &chosen, everyone.id)
        } else {
            Vec::new()
        };
        (overrides, chooses, settable)
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name(cx);
        if self.pending || name.is_empty() {
            return;
        }
        self.pending = true;
        self.error = None;
        let (overrides, _, _) = self.overrides();
        let (sync, community, ty, category, plugin_type) = (
            self.sync.clone(),
            self.community,
            self.kind.ty(),
            self.category,
            self.kind.plugin_type(),
        );
        cx.spawn_in(window, async move |form, cx| {
            let made = sync
                .create_channel(community, name, ty, category, overrides, plugin_type)
                .await;
            let _ = form.update_in(cx, |form, window, cx| match made {
                Ok(channel) => {
                    window.close_dialog(cx);
                    let readable = form.sync.store().channel(channel.id).is_some();
                    if readable && matches!(channel.ty, ChannelType::Text | ChannelType::Plugin) {
                        (form.opened)(channel.id, window, cx);
                    }
                }
                Err(error) => {
                    form.pending = false;
                    form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn category_choice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let categories: Vec<(CategoryId, String)> = self
            .sync
            .store()
            .categories(self.community)
            .iter()
            .map(|category| (category.id, category.name.clone()))
            .collect();
        if self.fixed || categories.is_empty() {
            return None;
        }
        let shown = self
            .category
            .and_then(|chosen| categories.iter().find(|(id, _)| *id == chosen))
            .map(|(_, name)| name.clone())
            .unwrap_or_else(tr::no_category);
        let view = cx.entity().downgrade();
        let choose = move |category: Option<CategoryId>| {
            let view = view.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |form: &mut CreateChannel, cx| {
                    form.category = category;
                    cx.notify();
                });
            }
        };
        let menu = Button::new("create-channel-category")
            .outline()
            .label(shown)
            .icon(KitIcon::new(Icon::CaretDown).small())
            .accessibility_label(tr::category_label())
            .named_menu(tr::category_label(), move |menu, _, _| {
                let menu = menu.item(PopupMenuItem::new(tr::no_category()).on_click(choose(None)));
                categories.iter().fold(menu, |menu, (id, name)| {
                    menu.item(PopupMenuItem::new(name.clone()).on_click(choose(Some(*id))))
                })
            });
        Some(labelled(tr::category_label().into(), menu))
    }
}

impl Render for CreateChannel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (overrides, chooses, settable) = self.overrides();
        let category_name = self
            .category
            .and_then(|category| self.sync.store().category(category).map(|c| c.name.clone()));
        let shut_out = {
            let store = self.sync.store();
            let category_layer: Vec<Override> = self
                .category
                .map(|category| {
                    store
                        .category_overrides(category)
                        .into_iter()
                        .map(Override::from)
                        .collect()
                })
                .unwrap_or_default();
            store.access(self.community).is_some_and(|access| {
                !explain(
                    &access,
                    Permission::ViewChannel,
                    &category_layer,
                    &overrides,
                )
                .0
            })
        };
        let mut options = vec![match category_name {
            None => PresetOption::of(Preset::Everyone),
            Some(category) => PresetOption {
                preset: Preset::Everyone,
                label: tr::access::presets::same_as_category(),
                hint: tr::access::presets::same_as_category_hint(category),
            },
        }];
        options.push(PresetOption::of(Preset::Private));
        // A voice channel has no posting to withhold.
        if self.kind == NewChannel::Text {
            options.push(PresetOption::of(Preset::ReadOnly));
        }
        let category = self.category_choice(cx);
        let presets = chooses.then(|| {
            v_flex()
                .gap_2()
                .child(preset_choices(
                    &options,
                    &settable,
                    self.preset,
                    &self.chosen,
                    cx,
                ))
                .child(hint(tr::access::create_note(), cx))
        });
        let theme = cx.theme();
        let ready = !self.pending && !self.name(cx).is_empty();
        v_flex()
            .id("create-channel")
            .gap_3()
            .max_h(rems(36.))
            .overflow_y_scroll()
            .child(labelled(
                tr::channel_name_label().into(),
                Input::new(&self.input).aria_label(tr::channel_name_label()),
            ))
            .children(category)
            .children(presets)
            .children(shut_out.then(|| {
                div()
                    .id("create-channel-shut-out")
                    .role(Role::Status)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(tr::access::shut_out())
            }))
            .children(failed("create-channel-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("create-channel-submit")
                        .primary()
                        .label(if self.pending {
                            tr::creating()
                        } else {
                            tr::create()
                        })
                        .disabled(!ready)
                        .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
                ),
            )
    }
}

pub struct CreateCategory {
    sync: Sync,
    community: CommunityId,
    input: Entity<InputState>,
    pending: bool,
    error: Option<String>,
    _events: Subscription,
}

impl CreateCategory {
    pub fn new(
        sync: Sync,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |form, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => form.submit(window, cx),
                // What was refused is being corrected: the refusal no longer applies.
                InputEvent::Change => form.error = None,
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        CreateCategory {
            sync,
            community,
            input,
            pending: false,
            error: None,
            _events: events,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.input.read(cx).value().trim().to_owned()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name(cx);
        if self.pending || name.is_empty() {
            return;
        }
        self.pending = true;
        self.error = None;
        let (sync, community) = (self.sync.clone(), self.community);
        cx.spawn_in(window, async move |form, cx| {
            let made = sync.create_category(community, name).await;
            let _ = form.update_in(cx, |form, window, cx| match made {
                Ok(_) => window.close_dialog(cx),
                Err(error) => {
                    form.pending = false;
                    form.error = Some(failure_text(&error, form.sync.client().base_url()));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for CreateCategory {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.pending && !self.name(cx).is_empty();
        v_flex()
            .gap_3()
            .child(labelled(
                tr::category_name_label().into(),
                Input::new(&self.input).aria_label(tr::category_name_label()),
            ))
            .children(failed("create-category-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("create-category-submit")
                        .primary()
                        .label(if self.pending {
                            tr::creating()
                        } else {
                            tr::create()
                        })
                        .disabled(!ready)
                        .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
                ),
            )
    }
}

/// Where the Add dialog is: choosing, or a form with its heading.
enum Step {
    Choose,
    Form(SharedString, AnyView),
}

pub struct AddView {
    sync: Sync,
    community: CommunityId,
    /// The category a channel is filed under, when added from one; then only channels are offered.
    category: Option<CategoryId>,
    opened: Opened,
    step: Step,
}

impl AddView {
    fn choose(&mut self, what: AddOption, window: &mut Window, cx: &mut Context<Self>) {
        let (sync, community, category, opened) = (
            self.sync.clone(),
            self.community,
            self.category,
            self.opened.clone(),
        );
        let (heading, form): (String, AnyView) = match what {
            AddOption::People => {
                let name = sync
                    .store()
                    .community(community)
                    .map(|community| community.name.clone())
                    .unwrap_or_default();
                (
                    tr::invite_dialog_heading(name),
                    cx.new(|cx| InviteManager::new(sync, community, window, cx))
                        .into(),
                )
            }
            AddOption::Kind { plugin_type, name } => {
                let form = cx.new(|cx| {
                    CreateChannel::new(
                        sync,
                        community,
                        NewChannel::Plugin(plugin_type),
                        category,
                        opened,
                        window,
                        cx,
                    )
                });
                (tr::plugins::new_channel_of_kind(name), form.into())
            }
            AddOption::Text | AddOption::Voice => {
                let kind = if what == AddOption::Text {
                    NewChannel::Text
                } else {
                    NewChannel::Voice
                };
                let text = kind == NewChannel::Text;
                let form = cx.new(|cx| {
                    CreateChannel::new(sync, community, kind, category, opened, window, cx)
                });
                let heading = if text {
                    tr::new_text_channel()
                } else {
                    tr::new_voice_channel()
                };
                (heading, form.into())
            }
            AddOption::Category => (
                tr::new_category(),
                cx.new(|cx| CreateCategory::new(sync, community, window, cx))
                    .into(),
            ),
        };
        self.step = Step::Form(heading.into(), form);
        cx.notify();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AddOption {
    People,
    Text,
    Voice,
    /// A kind of channel a plugin the deployment runs adds; the deployment refuses one whose
    /// plugin does not run in the community, saying so.
    Kind {
        plugin_type: String,
        name: String,
    },
    Category,
}

impl AddOption {
    fn id(&self) -> SharedString {
        match self {
            AddOption::People => "add-People".into(),
            AddOption::Text => "add-Text".into(),
            AddOption::Voice => "add-Voice".into(),
            AddOption::Kind { plugin_type, .. } => format!("add-kind-{plugin_type}").into(),
            AddOption::Category => "add-Category".into(),
        }
    }
}

impl Render for AddView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        match &self.step {
            Step::Form(heading, form) => v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("add-back")
                                .ghost()
                                .small()
                                .icon(Icon::ArrowLeft.along_text())
                                .accessibility_label(tr::back())
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.step = Step::Choose;
                                    cx.notify();
                                })),
                        )
                        .child(
                            spoken::heading("add-heading", 2, heading.clone())
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                )
                .child(form.clone()),
            Step::Choose => {
                let (people, channels, categories) = offers(&self.sync, self.community);
                let people = people && self.category.is_none();
                let categories = categories && self.category.is_none();
                let kinds: Vec<(AddOption, bool, String, String)> = self
                    .sync
                    .store()
                    .plugins()
                    .iter()
                    .flat_map(|plugin| {
                        plugin.channel_types.iter().map(|kind| {
                            (
                                AddOption::Kind {
                                    plugin_type: kind.plugin_type.clone(),
                                    name: kind.name.clone(),
                                },
                                channels,
                                kind.name.clone(),
                                tr::plugins::channel_kind_hint(&plugin.name),
                            )
                        })
                    })
                    .collect();
                let options = [
                    (
                        AddOption::People,
                        people,
                        tr::add_options::user(),
                        tr::add_options::user_hint(),
                    ),
                    (
                        AddOption::Text,
                        channels,
                        tr::add_options::text_channel(),
                        tr::add_options::text_channel_hint(),
                    ),
                    (
                        AddOption::Voice,
                        channels,
                        tr::add_options::voice_channel(),
                        tr::add_options::voice_channel_hint(),
                    ),
                ]
                .into_iter()
                .chain(kinds)
                .chain([(
                    AddOption::Category,
                    categories,
                    tr::add_options::category(),
                    tr::add_options::category_hint(),
                )]);
                v_flex().gap_2().children(options.filter(|o| o.1).map(
                    |(option, _, title, help)| {
                        v_flex()
                            .id(option.id())
                            .role(Role::Button)
                            .aria_label(title.clone())
                            .aria_description(help.clone())
                            .gap_0p5()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .tab_index(0)
                            .hover(|row| row.bg(theme.accent))
                            .focus_visible(|row| row.bg(theme.accent))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.choose(option.clone(), window, cx)
                            }))
                            .child(div().font_weight(FontWeight::MEDIUM).child(title))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(help),
                            )
                            .test_support()
                    },
                ))
            }
        }
    }
}

/// Opens "Add new…" for `community`, or, given a category, the choice of a text or voice
/// channel filed under it.
pub fn open_add(
    sync: &Sync,
    community: CommunityId,
    category: Option<CategoryId>,
    opened: Opened,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match category.and_then(|c| sync.store().category(c).map(|c| c.name.clone())) {
        Some(name) => tr::add_to_category(name),
        None => tr::add_new(),
    };
    let view = cx.new(|_| AddView {
        sync: sync.clone(),
        community,
        category,
        opened,
        step: Step::Choose,
    });
    dialogs::open(window, cx, Enter::InFields, move |dialog, _, _| {
        dialog.title(title.clone()).child(view.clone())
    });
}

/// The sidebar's "Add new…" under the channels, offered when the caller may add anything.
pub fn add_button(sync: &Sync, community: CommunityId, opened: Opened) -> Option<AnyElement> {
    let (people, channels, categories) = offers(sync, community);
    if !people && !channels && !categories {
        return None;
    }
    let sync = sync.clone();
    Some(
        div()
            .mt_3()
            .px_1()
            .child(
                Button::new("add-new")
                    .outline()
                    .w_full()
                    .label(tr::add_new())
                    .on_click(move |_, window, cx| {
                        open_add(&sync, community, None, opened.clone(), window, cx)
                    }),
            )
            .into_any_element(),
    )
}
