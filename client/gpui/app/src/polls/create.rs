//! Opening a poll from the message box (`CreatePollDialog.tsx`): its question, two or more
//! options each with an emoji if wanted, single or multiple choice, how long it stays open,
//! whether voters may write in answers, and whether it is anonymous. The deployment's limits
//! (`Limits`) bound the form as they bind the request, so it refuses what the deployment would;
//! until they are known, nothing can be added, removed, or sent. A poll made is posted, or held
//! for the channel's mana, shown under the box as any held message is, and the dialog closes.

use crate::dialogs::{self, Enter, LargeDialog as _};
use crate::emoji_picker::{self, Clearing};
use crate::failure::failure_text;
use crate::icons::Icon;
use crate::layout::IconButton as _;
use crate::manage::{failed, hint, labelled};
use crate::named_menu::NamedDropdownMenu as _;
use crate::polls::keep_line_within;
use crate::theme::ActiveTokens as _;
use aspen_client_api::PollCreateRequest;
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_wire::ChannelId;
use aspen_wire::limits::Limits;
use aspen_wire::poll::PollOption;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// How long a poll may stay open, in the order offered, with each one's name.
const DURATIONS: [(u32, fn() -> String); 6] = [
    (5 * 60, tr::poll::durations::five_minutes),
    (60 * 60, tr::poll::durations::hour),
    (4 * 60 * 60, tr::poll::durations::four_hours),
    (24 * 60 * 60, tr::poll::durations::day),
    (3 * 24 * 60 * 60, tr::poll::durations::three_days),
    (7 * 24 * 60 * 60, tr::poll::durations::week),
];
/// A day, offered first.
const DEFAULT_DURATION: usize = 3;
/// The options a form opens with, before the deployment's limits are known.
const FIRST_OPTIONS: usize = 2;

/// Opens the form that makes a poll in `channel`.
pub fn open_create_poll(sync: &Sync, channel: ChannelId, window: &mut Window, cx: &mut App) {
    let sync = sync.clone();
    let form = cx.new(|cx| PollForm::new(sync, channel, window, cx));
    let question = form.read(cx).question.clone();
    dialogs::open(window, cx, Enter::InFields, move |dialog, _, _| {
        dialog
            .title(tr::poll::heading())
            .w(px(520.))
            .large()
            .child(form.clone())
    });
    question.update(cx, |question, cx| question.focus(window, cx));
}

/// An option being written: its text, and its emoji if one was chosen.
struct OptionField {
    /// Stays with the option while those above it are removed, so its controls keep their ids.
    key: usize,
    input: Entity<InputState>,
    emoji: Option<String>,
    _events: Subscription,
}

pub struct PollForm {
    sync: Sync,
    channel: ChannelId,
    question: Entity<InputState>,
    options: Vec<OptionField>,
    next_key: usize,
    multiple_choice: bool,
    /// Which of [`DURATIONS`].
    duration: usize,
    allow_write_ins: bool,
    anonymous: bool,
    pending: bool,
    error: Option<String>,
    _question: Subscription,
}

impl PollForm {
    fn new(sync: Sync, channel: ChannelId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let question =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr::poll::question_placeholder()));
        let watch = cx.subscribe_in(&question, window, |form, input, event, window, cx| {
            form.edited(
                input,
                event,
                |limits| limits.poll_question_chars,
                window,
                cx,
            )
        });
        let mut form = PollForm {
            sync,
            channel,
            question,
            options: Vec::new(),
            next_key: 0,
            multiple_choice: false,
            duration: DEFAULT_DURATION,
            allow_write_ins: false,
            anonymous: false,
            pending: false,
            error: None,
            _question: watch,
        };
        for _ in 0..FIRST_OPTIONS {
            form.add_option(window, cx);
        }
        form
    }

    fn limits(&self) -> Option<Limits> {
        self.sync.client().known_limits()
    }

    /// Follows a field's edit: Enter sends the form, and what is typed is kept within the
    /// deployment's limit for the field, `limit` of its limits.
    fn edited(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        limit: fn(&Limits) -> u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            InputEvent::Change => {
                // What was refused is being corrected: the refusal no longer applies.
                self.error = None;
                let max = self.limits().map(|limits| limit(&limits) as usize);
                keep_line_within(input, max, window, cx);
                cx.notify();
            }
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn add_option(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = tr::poll::option_placeholder(self.options.len() + 1);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let events = cx.subscribe_in(&input, window, |form, input, event, window, cx| {
            form.edited(input, event, |limits| limits.poll_option_chars, window, cx)
        });
        self.options.push(OptionField {
            key: self.next_key,
            input,
            emoji: None,
            _events: events,
        });
        self.next_key += 1;
    }

    /// The options written, trimmed, those left empty left out.
    fn written_options(&self, cx: &App) -> Vec<PollOption> {
        self.options
            .iter()
            .filter_map(|option| {
                let label = option.input.read(cx).value().trim().to_owned();
                (!label.is_empty()).then(|| PollOption {
                    label,
                    emoji: option.emoji.clone(),
                })
            })
            .collect()
    }

    fn request(&self, cx: &App) -> Option<PollCreateRequest> {
        let limits = self.limits()?;
        let question = self.question.read(cx).value().trim().to_owned();
        let options = self.written_options(cx);
        if question.is_empty() || options.len() < limits.poll_min_options as usize {
            return None;
        }
        Some(PollCreateRequest {
            question,
            options,
            multiple_choice: self.multiple_choice,
            allow_write_ins: self.allow_write_ins,
            anonymous: self.anonymous,
            duration_seconds: DURATIONS[self.duration].0,
        })
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(request) = self.request(cx) else {
            return;
        };
        self.pending = true;
        self.error = None;
        let (sync, channel) = (self.sync.clone(), self.channel);
        cx.spawn_in(window, async move |form, cx| {
            let made = sync.create_poll(channel, &request).await;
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

    fn option_rows(&self, limits: Option<Limits>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let removable =
            limits.is_some_and(|limits| self.options.len() > limits.poll_min_options as usize);
        self.options
            .iter()
            .enumerate()
            .map(|(at, option)| {
                let (key, n) = (option.key, at + 1);
                let label = tr::poll::option_placeholder(n);
                let emoji_label = match option.emoji {
                    None => tr::poll::pick_emoji(n),
                    Some(_) => tr::poll::change_emoji(n),
                };
                let trigger = Button::new(("poll-option-emoji", key))
                    .ghost()
                    .flex_none()
                    .accessibility_label(emoji_label.clone())
                    .tooltip(emoji_label.clone());
                let trigger = match option.emoji.clone() {
                    // Held to the icon button's square, so a picked emoji leaves the fields
                    // lined up.
                    Some(emoji) => trigger
                        .size_8()
                        .p_0()
                        .child(div().text_base().line_height(rems(1.)).child(emoji)),
                    None => trigger.icon(Icon::Smiley),
                };
                let form = cx.entity().downgrade();
                let chosen = option.emoji.clone();
                let on_pick: emoji_picker::OnPick = Rc::new(move |picked, _, cx| {
                    let picked = picked.reference();
                    let _ = form.update(cx, |form, cx| {
                        if let Some(option) = form.options.iter_mut().find(|held| held.key == key) {
                            // Picking the emoji already chosen takes it off.
                            option.emoji =
                                (option.emoji.as_deref() != Some(&picked)).then_some(picked);
                        }
                        cx.notify();
                    });
                });
                let form = cx.entity().downgrade();
                let clearing = chosen.map(|_| Clearing {
                    label: tr::poll::clear_emoji().into(),
                    on_clear: Rc::new(move |_, cx| {
                        let _ = form.update(cx, |form, cx| {
                            if let Some(option) =
                                form.options.iter_mut().find(|held| held.key == key)
                            {
                                option.emoji = None;
                            }
                            cx.notify();
                        });
                    }),
                });
                let remove = tr::poll::remove_option(n);
                h_flex()
                    .gap_1()
                    .child(emoji_picker::choice_popover(
                        ("poll-option-picker", key),
                        trigger,
                        emoji_label,
                        self.sync.clone(),
                        on_pick,
                        clearing,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&option.input).aria_label(label)),
                    )
                    .child(
                        Button::new(("poll-option-remove", key))
                            .ghost()
                            .flex_none()
                            .around(Icon::X, 16., 6.)
                            .accessibility_label(remove.clone())
                            .tooltip(remove)
                            .disabled(!removable)
                            .on_click(cx.listener(move |form, _, _, cx| {
                                form.options.retain(|held| held.key != key);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn duration_field(&self, cx: &mut Context<Self>) -> Div {
        let label = tr::poll::duration();
        let (chosen, form) = (self.duration, cx.entity().downgrade());
        let button = Button::new("poll-duration")
            .outline()
            .label((DURATIONS[chosen].1)())
            .dropdown_caret(true)
            .accessibility_label(label.clone())
            .named_menu(label.clone(), move |menu, _, _| {
                DURATIONS
                    .iter()
                    .enumerate()
                    .fold(menu, |menu, (at, (_, name))| {
                        let form = form.clone();
                        menu.item(PopupMenuItem::new(name()).checked(at == chosen).on_click(
                            move |_, _, cx| {
                                let _ = form.update(cx, |form, cx| {
                                    form.duration = at;
                                    cx.notify();
                                });
                            },
                        ))
                    })
            });
        labelled(label.into(), button)
    }
}

/// A choice with what it means under its name.
fn explained(name: String, meaning: String, cx: &App) -> Div {
    v_flex()
        .child(div().font_weight(FontWeight::MEDIUM).child(name))
        .child(
            div()
                .text_xs()
                .text_color(cx.tokens().ink_muted)
                .child(meaning),
        )
}

impl Render for PollForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let limits = self.limits();
        let ready = !self.pending && self.request(cx).is_some();
        let addable =
            limits.is_some_and(|limits| self.options.len() < limits.poll_max_options as usize);
        let options = self.option_rows(limits, cx);
        v_flex()
            .id("poll-form")
            .gap_4()
            .children(failed("poll-failed", self.error.clone(), cx))
            .child(labelled(
                tr::poll::question().into(),
                Input::new(&self.question).aria_label(tr::poll::question()),
            ))
            .child(
                v_flex()
                    .id("poll-options")
                    .role(Role::Group)
                    .aria_label(tr::poll::options())
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::poll::options()),
                    )
                    .child(v_flex().gap_1p5().children(options))
                    .child(
                        h_flex().child(
                            Button::new("poll-add-option")
                                .outline()
                                .small()
                                .icon(Icon::Plus.sized(14.))
                                .label(tr::poll::add_option())
                                .disabled(!addable)
                                .on_click(cx.listener(|form, _, window, cx| {
                                    form.add_option(window, cx);
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(labelled(
                tr::poll::choices().into(),
                RadioGroup::horizontal("poll-choices")
                    .gap_2()
                    .child(
                        Radio::new("poll-single")
                            .accessibility_label(tr::poll::single_choice())
                            .child(explained(
                                tr::poll::single_choice(),
                                tr::poll::single_choice_hint(),
                                cx,
                            )),
                    )
                    .child(
                        Radio::new("poll-multiple")
                            .accessibility_label(tr::poll::multiple_choice())
                            .child(explained(
                                tr::poll::multiple_choice(),
                                tr::poll::multiple_choice_hint(),
                                cx,
                            )),
                    )
                    .selected_index(Some(usize::from(self.multiple_choice)))
                    .on_change(cx.listener(|form, at: &usize, _, cx| {
                        form.multiple_choice = *at == 1;
                        cx.notify();
                    })),
            ))
            .child(self.duration_field(cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("poll-write-ins")
                            .label(tr::poll::allow_write_ins())
                            .checked(self.allow_write_ins)
                            .on_click(cx.listener(|form, checked: &bool, _, cx| {
                                form.allow_write_ins = *checked;
                                cx.notify();
                            })),
                    )
                    .child(hint(tr::poll::allow_write_ins_hint(), cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("poll-anonymous")
                            .label(tr::poll::anonymous())
                            .checked(self.anonymous)
                            .on_click(cx.listener(|form, checked: &bool, _, cx| {
                                form.anonymous = *checked;
                                cx.notify();
                            })),
                    )
                    .child(hint(tr::poll::anonymous_hint(), cx)),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("poll-create")
                        .primary()
                        .label(if self.pending {
                            tr::poll::creating()
                        } else {
                            tr::poll::create()
                        })
                        .disabled(!ready)
                        .on_click(cx.listener(|form, _, window, cx| form.submit(window, cx))),
                ),
            )
    }
}
