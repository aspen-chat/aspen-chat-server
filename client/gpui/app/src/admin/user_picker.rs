//! Choosing one of the deployment's users by typing their username or display name
//! (`AdminUserPicker.tsx`), searched in the dashboard's user directory, for whoever may read it.
//! Emptying the field chooses no one, as does the option named for anyone, which the list offers
//! while nothing narrows it (`useAnyoneOption`). The list shows while the field has the focus;
//! Enter chooses the first it offers.

use crate::manage::labelled;
use crate::waiting;
use aspen_client_api::AdminUserEntry;
use aspen_client_core::i18n::tr;
use aspen_client_core::identity::name_shown;
use aspen_client_core::sync::{DirectoryQuery, Sync};
use aspen_wire::UserId;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// How long typing pauses before the search is sent, as the directories' searches pause.
const SEARCH_DELAY: Duration = Duration::from_millis(aspen_client_core::admin::SEARCH_DELAY_MS);

/// How many people a search offers.
const OFFERED: i64 = 10;

/// Told whom the picker now names, or `None` once it names no one.
pub type OnPick = Rc<dyn Fn(Option<UserId>, &mut Window, &mut App)>;

/// What a person in the deployment's directory is called (`identity::name_shown`).
pub(super) fn name_of(user: &AdminUserEntry) -> String {
    name_shown(user.display_name.as_deref(), &user.name).to_owned()
}

/// What the last search found, and for which text.
struct Found {
    of: String,
    users: Vec<AdminUserEntry>,
    error: Option<String>,
}

pub struct AdminUserPicker {
    sync: Sync,
    label: SharedString,
    anyone: SharedString,
    input: Entity<InputState>,
    chosen: Option<AdminUserEntry>,
    /// Whether the list shows: from the field's focus or an edit until a choice or the blur.
    open: bool,
    found: Option<Found>,
    on_pick: OnPick,
    searching: Option<Task<()>>,
    _typed: Subscription,
}

impl AdminUserPicker {
    pub fn new(
        sync: Sync,
        label: impl Into<SharedString>,
        anyone: impl Into<SharedString>,
        on_pick: OnPick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let anyone = anyone.into();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(anyone.clone()));
        let typed = cx.subscribe_in(
            &input,
            window,
            |picker, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    picker.open = true;
                    picker.typed(window, cx);
                }
                InputEvent::Focus => {
                    picker.open = true;
                    cx.notify();
                }
                InputEvent::Blur => {
                    picker.open = false;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => picker.pick_first(window, cx),
            },
        );
        let mut picker = AdminUserPicker {
            sync,
            label: label.into(),
            anyone,
            input,
            chosen: None,
            open: false,
            found: None,
            on_pick,
            searching: None,
            _typed: typed,
        };
        picker.search(String::new(), cx);
        picker
    }

    /// What narrows the list: nothing while the field shows whom it names.
    fn sought(&self, cx: &App) -> String {
        let text = self.input.read(cx).value().trim().to_owned();
        match &self.chosen {
            Some(chosen) if text == name_of(chosen) => String::new(),
            Some(_) | None => text,
        }
    }

    fn typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).value().trim().is_empty() && self.chosen.take().is_some() {
            (self.on_pick)(None, window, cx);
        }
        let sought = self.sought(cx);
        if self.found.as_ref().is_none_or(|found| found.of != sought) {
            self.search(sought, cx);
        }
        cx.notify();
    }

    fn search(&mut self, sought: String, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        self.searching = Some(cx.spawn(async move |picker, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let query = DirectoryQuery {
                name: sought.clone(),
                sort: None,
                offset: 0,
                size: OFFERED,
            };
            let answer = sync.admin_users(&query, false).await;
            let _ = picker.update(cx, |picker, cx| {
                picker.found = Some(match answer {
                    Ok(page) => Found {
                        of: sought,
                        users: page.rows,
                        error: None,
                    },
                    Err(error) => Found {
                        of: sought,
                        users: Vec::new(),
                        error: Some(crate::failure::failure_text(
                            &error,
                            picker.sync.client().base_url(),
                        )),
                    },
                });
                picker.searching = None;
                cx.notify();
            });
        }));
    }

    /// Chooses the first the list offers: anyone while nothing narrows it, else the first found.
    fn pick_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sought = self.sought(cx);
        if sought.is_empty() {
            self.pick(None, window, cx);
            return;
        }
        let first = self
            .found
            .as_ref()
            .filter(|found| found.of == sought)
            .and_then(|found| found.users.first().cloned());
        if let Some(first) = first {
            self.pick(Some(first), window, cx);
        }
    }

    fn pick(&mut self, user: Option<AdminUserEntry>, window: &mut Window, cx: &mut Context<Self>) {
        let shown = user.as_ref().map(name_of).unwrap_or_default();
        let changed = user.as_ref().map(|user| user.id) != self.chosen.as_ref().map(|user| user.id);
        self.chosen = user;
        self.input
            .update(cx, |input, cx| input.set_value(shown, window, cx));
        // Choosing again whom the field already shows tells the caller nothing.
        if changed {
            (self.on_pick)(self.chosen.as_ref().map(|user| user.id), window, cx);
        }
        self.open = false;
        cx.notify();
    }

    fn option(
        &self,
        id: impl Into<ElementId>,
        name: String,
        detail: Option<String>,
        user: Option<AdminUserEntry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .id(id)
            .role(Role::ListBoxOption)
            .aria_label(name.clone())
            .aria_selected(
                user.as_ref().map(|user| user.id) == self.chosen.as_ref().map(|user| user.id),
            )
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(theme.accent))
            // Chosen as the button goes down, before the field's blur closes the list.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |picker, _, window, cx| picker.pick(user.clone(), window, cx)),
            )
            .child(div().truncate().child(name))
            .children(detail.map(|detail| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(detail)
            }))
            .test_support()
            .into_any_element()
    }
}

impl Render for AdminUserPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.open.then(|| {
            let (border, muted) = (cx.theme().border, cx.theme().muted_foreground);
            let sought = self.sought(cx);
            let current = self.found.as_ref().filter(|found| found.of == sought);
            let mut rows: Vec<AnyElement> = Vec::new();
            if sought.is_empty() {
                rows.push(self.option(
                    "admin-user-anyone",
                    self.anyone.to_string(),
                    None,
                    None,
                    cx,
                ));
            }
            let users = current.map(|found| found.users.clone()).unwrap_or_default();
            for (at, user) in users.into_iter().enumerate() {
                let handle = match &user.home_domain {
                    Some(domain) => format!("{}@{domain}", user.name),
                    None => user.name.clone(),
                };
                rows.push(self.option(
                    ("admin-user-option", at),
                    name_of(&user),
                    Some(handle),
                    Some(user),
                    cx,
                ));
            }
            let empty = match current {
                None => Some(
                    waiting::loading("user-picker-loading")
                        .gap_1()
                        .p_1()
                        .children((0..3).map(|_| waiting::skeleton().h(px(20.)).w_full()))
                        .into_any_element(),
                ),
                Some(found) if found.users.is_empty() => Some(
                    div()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(muted)
                        .child(found.error.clone().unwrap_or_else(tr::members::none_found))
                        .into_any_element(),
                ),
                Some(_) => None,
            };
            v_flex()
                .id("admin-user-options")
                .role(Role::ListBox)
                .aria_label(self.label.clone())
                .max_h(rems(18.))
                .overflow_y_scroll()
                .border_1()
                .border_color(border)
                .rounded_md()
                .p_1()
                .children(rows)
                .children(empty)
        });
        v_flex()
            .gap_1()
            .max_w(px(320.))
            .child(labelled(
                self.label.clone(),
                Input::new(&self.input).aria_label(self.label.clone()),
            ))
            .children(list)
    }
}
