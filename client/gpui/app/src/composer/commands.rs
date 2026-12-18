//! Bots' commands in the message box (`useCommandLine`). A text beginning with `/` is a command
//! of one of the bots that can see the channel, and turns tagging, emoji completion, and
//! emoticons off. While its name is typed, the bots' commands are offered (name, bot, and what it
//! does in the reader's language where the bot gave one), and picking one where another bot
//! answers to the same name writes that bot's tag after it, which is how a line says which it
//! means. While an argument is typed, the command's form shows above the box, the parameter at
//! the caret marked, with what it takes, a warning where a `regex` value does not match, and
//! suggestions of its type: people, roles, channels, communities, and the account's other
//! deployments by name, each remembered as what it names (`PickedText`), so sending gives the id
//! of what was picked whatever else shares its name (a deployment's id being its domain). The
//! keyboard and the list work as the box's other completions do (`completions`).
//!
//! Sending reads the line (`core::composer::commands`): a line naming a command here is invoked,
//! one naming a command two bots answer is refused in the box, naming both, and any other is sent
//! as a message. A command is run when it is sent, so it cannot be scheduled.

use super::Composer;
use super::completions::{Chosen, Row};
use super::field::Field;
use crate::avatar::{AvatarSize, avatar};
use crate::fonts::CodeFont;
use crate::icons::Icon;
use aspen_client_api::{BotCommands, Command, Parameter, ParameterType};
use aspen_client_core::composer::commands::{
    CommandLine, ParameterAt, Prepared, Token, command_name_at, describe, invocation,
    matches_pattern, offered_commands, parameter_at, picked_as, prepare, quote_argument,
    read_command_line, resolve_typed, same_name, takes, typed_parameters,
};
use aspen_client_core::composer::picks::{PickKind, PickTarget, PickedText, splice, trim_picked};
use aspen_client_core::deployments::Deployments;
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::net::Error;
use aspen_client_core::store::RecordStore;
use aspen_client_core::sync::{Sent, Sync};
use aspen_wire::{AttachmentId, ChannelId, CommunityId, IconId, MessageId, UserId};
use gpui_kit::component::{ActiveTheme, Icon as Glyph, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::RefCell;

/// The most suggestions offered at once (`MAX_SUGGESTIONS`).
const MAX_SUGGESTIONS: usize = 8;

/// What the box remembers of the command line between edits.
#[derive(Default)]
pub struct Commanding {
    /// The chosen suggestion, by its place in the list.
    pub(super) active: usize,
    /// Which list was dismissed: the name as typed, or the argument by its parameter and where
    /// its word begins. It stays closed there.
    pub(super) dismissed_at: Option<String>,
    /// Whether sending has asked for the channel's commands, which had not been read: sending
    /// again goes ahead with what was read, as a message where nothing could be.
    asked_on_send: bool,
    /// The last value checked against a pattern, and whether it matched, so a pattern is
    /// compiled once per value rather than once per frame.
    checked: RefCell<Option<(String, String, bool)>>,
}

impl Commanding {
    /// Forgets where the list was dismissed, once the box holds other text.
    pub fn reset(&mut self) {
        self.active = 0;
        self.dismissed_at = None;
        self.asked_on_send = false;
    }

    fn fits(&self, pattern: &str, value: &str) -> bool {
        let mut checked = self.checked.borrow_mut();
        if let Some((held_pattern, held_value, fits)) = checked.as_ref()
            && held_pattern == pattern
            && held_value == value
        {
            return *fits;
        }
        let fits = matches_pattern(pattern, value);
        *checked = Some((pattern.to_owned(), value.to_owned(), fits));
        fits
    }
}

/// A row's picture.
#[derive(Clone)]
pub enum Leading {
    /// The picture of a person, a bot, or a community, or the first letter of its name where it
    /// has none.
    Picture {
        name: String,
        icon: Option<IconId>,
    },
    Icon(Icon),
}

/// A completion: the text it puts in the box, and for a value, what that text stands for.
#[derive(Clone)]
pub struct Completion {
    /// Replaces the text from `from` to the caret; a space follows it.
    pub text: String,
    pub from: usize,
    pub label: String,
    pub detail: Option<String>,
    pub description: Option<String>,
    pub leading: Leading,
    pub target: Option<PickTarget>,
}

/// The command's form above the box, while one of its arguments is typed.
pub struct Hint {
    pub command: String,
    /// Each parameter as the form writes it (`<name>`, or `[name]` where it may be left out),
    /// and whether it is the one at the caret.
    pub parameters: Vec<(String, bool)>,
    pub name: String,
    pub optional: bool,
    pub takes: Option<String>,
    pub description: String,
    /// Whether the value typed matches the parameter's pattern, or there is none to match.
    pub fits: bool,
}

impl Hint {
    /// The form as assistive technology reads it, in one piece.
    fn spoken(&self) -> String {
        let form = std::iter::once(format!("/{}", self.command))
            .chain(self.parameters.iter().map(|(text, _)| text.clone()))
            .collect::<Vec<_>>()
            .join(" ");
        let mut parts = vec![form, self.name.clone()];
        if self.optional {
            parts.push(tr::commands::optional());
        }
        parts.extend(self.takes.clone());
        parts.push(self.description.clone());
        if !self.fits {
            parts.push(tr::commands::does_not_fit(&self.name));
        }
        parts.join(". ")
    }
}

/// What a command line offers at the caret.
pub struct CommandCompletions {
    pub shown: Vec<Completion>,
    pub current: usize,
    /// Which list this is, for dismissing it.
    pub key: Option<String>,
    pub label: String,
    /// The parameter whose values are offered; `None` while the name is typed.
    pub parameter: Option<String>,
    pub hint: Option<Hint>,
}

impl CommandCompletions {
    pub fn announcement(&self) -> String {
        let count = self.shown.len();
        match (&self.parameter, count) {
            (_, 0) => String::new(),
            (None, _) => tr::commands::suggestions_announcement(count),
            (Some(parameter), _) => tr::commands::values_announcement(count, parameter),
        }
    }
}

/// What sending the box's text is to do.
pub(super) enum Sending {
    Message,
    Command(Box<ToInvoke>),
    /// Nothing now: the line was refused, or sending waits for the channel's commands.
    Stop,
}

/// A command line read as sending began, to be invoked once its files are named.
pub(super) struct ToInvoke {
    line: PickedText,
    bot: UserId,
    command: Command,
    arguments_at: usize,
    community: Option<CommunityId>,
}

/// Invokes `to_invoke` in `channel`, or for a box that starts a thread, in the thread `starter`
/// starts, which is made first: a command is checked against the channel it is invoked in.
pub(super) async fn invoke(
    sync: &Sync,
    channel: ChannelId,
    starter: Option<MessageId>,
    to_invoke: ToInvoke,
    attachments: Vec<AttachmentId>,
) -> Result<Sent, Error> {
    let target = match starter {
        Some(starter) => sync.open_thread(starter).await?.id,
        None => channel,
    };
    let invoked = {
        let store = sync.store();
        invocation(
            &to_invoke.line,
            to_invoke.bot,
            &to_invoke.command,
            to_invoke.arguments_at,
            &attachments,
            |type_, value| resolve_typed(&store, to_invoke.community, type_, value),
        )
    };
    sync.invoke_command(target, invoked).await
}

impl Field {
    /// Reads the channel's commands where the text is a command line and they are not held;
    /// the store drops them when they may have changed, and they are read again here.
    pub(super) fn load_commands_if_needed(&self) {
        if self.command_line() && self.sync.store().commands(self.channel).is_none() {
            // Shared by whoever asks meanwhile; its answer reaches the box through the store.
            drop(self.sync.load_commands(self.channel));
        }
    }

    /// The person a command's argument names as typed so far, while the argument at the caret
    /// takes a person, for the member search.
    pub(super) fn person_typed(&self, store: &RecordStore) -> Option<String> {
        let lists = store.commands(self.channel)?;
        let offered = offered_commands(lists);
        let (command, at) = self.argument_at(store, &offered)?;
        let parameters = typed_parameters(command);
        let parameter = parameters.get(at.index)?;
        (parameter.type_ == ParameterType::UserId).then(|| unprefixed(&at.token.value).to_owned())
    }

    /// The command the line names and the argument at the caret, while the caret is past the
    /// name.
    fn argument_at<'a>(
        &self,
        store: &RecordStore,
        offered: &[aspen_client_core::composer::commands::Offered<'a>],
    ) -> Option<(&'a Command, ParameterAt)> {
        let text = &self.written.text;
        let username_of = |bot: UserId| {
            store
                .user(bot)
                .map(|user| aspen_client_core::identity::username(user).to_owned())
        };
        match read_command_line(text, offered, username_of)? {
            CommandLine::Command {
                command,
                arguments_at,
                ..
            } => {
                let at = parameter_at(text, arguments_at, self.caret, command)?;
                Some((command, at))
            }
            CommandLine::Unknown { .. } | CommandLine::Ambiguous { .. } => None,
        }
    }

    /// What the command line offers at the caret, unless there is nothing to offer and no form
    /// to show.
    pub(super) fn command_completions(&self, store: &RecordStore) -> Option<CommandCompletions> {
        let text = &self.written.text;
        let lists: &[BotCommands] = store.commands(self.channel).unwrap_or_default();
        let offered = offered_commands(lists);
        let naming = command_name_at(text, self.caret);
        let argument = match naming {
            Some(_) => None,
            None => self.argument_at(store, &offered),
        };
        let parameters = argument
            .as_ref()
            .map(|(command, _)| typed_parameters(command))
            .unwrap_or_default();
        let parameter: Option<&Parameter> = argument
            .as_ref()
            .and_then(|(_, at)| parameters.get(at.index).copied());
        let key = match (naming, &argument) {
            (Some(_), _) => Some(format!("name:{text}")),
            (None, Some((_, at))) => Some(format!("{}:{}", at.index, at.token.start)),
            (None, None) => None,
        };
        let dismissed = key.is_none() || key == self.commanding.dismissed_at;
        let mut label = tr::commands::suggestions();
        let mut shown = Vec::new();
        let mut values_of = None;
        if !dismissed {
            if let Some(query) = naming {
                shown = commands_named(store, &offered, query);
            } else if let (Some((_, at)), Some(parameter)) = (&argument, parameter) {
                label = tr::commands::values(&*parameter.name);
                values_of = Some(parameter.name.to_string());
                shown = self.values_of(store, parameter.type_, &at.token);
            }
        }
        shown.truncate(MAX_SUGGESTIONS);
        let hint = argument
            .as_ref()
            .zip(parameter)
            .map(|((command, at), parameter)| self.hint_of(command, parameter, &at.token));
        if shown.is_empty() && hint.is_none() {
            return None;
        }
        let current = self.commanding.active.min(shown.len().saturating_sub(1));
        Some(CommandCompletions {
            shown,
            current,
            key,
            label,
            parameter: values_of,
            hint,
        })
    }

    fn hint_of(&self, command: &Command, parameter: &Parameter, token: &Token) -> Hint {
        let fits = parameter.type_ != ParameterType::Regex
            || token.value.is_empty()
            || self.commanding.fits(
                parameter.pattern.as_deref().unwrap_or_default(),
                &token.value,
            );
        Hint {
            command: command.name.to_string(),
            parameters: command
                .parameters
                .iter()
                .flatten()
                .map(|each| {
                    let written = if each.optional == Some(true) {
                        format!("[{}]", each.name.as_str())
                    } else {
                        format!("<{}>", each.name.as_str())
                    };
                    (written, std::ptr::eq(each, parameter))
                })
                .collect(),
            name: parameter.name.to_string(),
            optional: parameter.optional == Some(true),
            takes: takes(parameter.type_),
            description: describe(
                &parameter.description,
                &parameter.descriptions,
                &i18n::shown().locale,
            )
            .to_owned(),
            fits,
        }
    }

    /// Values of a parameter of `type_` whose name or written form holds the word typed.
    fn values_of(
        &self,
        store: &RecordStore,
        type_: ParameterType,
        token: &Token,
    ) -> Vec<Completion> {
        let query = unprefixed(&token.value).to_lowercase();
        let Some(kind) = picked_as(type_) else {
            return Vec::new();
        };
        let mut values = Vec::new();
        let mut offer = |id, written, name, detail, leading| {
            values.extend(offered(
                &query, token, kind, id, written, name, detail, leading,
            ));
        };
        let community = self.community(store);
        match type_ {
            ParameterType::UserId => {
                let people = match community {
                    Some(community) => self.members_for(store, community, &query),
                    None => store
                        .channel(self.channel)
                        .map(|channel| {
                            channel
                                .recipients
                                .iter()
                                .filter_map(|user| store.user(*user))
                                .collect()
                        })
                        .unwrap_or_default(),
                };
                let mut seen = std::collections::HashSet::new();
                for user in people.into_iter().filter(|user| seen.insert(user.id)) {
                    let called = community
                        .and_then(|community| store.nickname(community, user.id))
                        .unwrap_or_else(|| shown_name(user))
                        .to_owned();
                    offer(
                        user.id.0.to_string(),
                        format!("@{}", aspen_client_core::identity::username(user)),
                        called.clone(),
                        Some(handle_of(user)),
                        Leading::Picture {
                            name: called,
                            icon: user.icon,
                        },
                    );
                }
            }
            ParameterType::RoleId => {
                for role in community.map(|c| store.roles(c)).unwrap_or_default() {
                    let written = format!("@{}", role.name);
                    offer(
                        role.id.0.to_string(),
                        written.clone(),
                        written,
                        None,
                        Leading::Icon(Icon::Users),
                    );
                }
            }
            ParameterType::ChannelId => {
                for channel in community.map(|c| store.channels(c)).unwrap_or_default() {
                    let written = format!("#{}", channel.name);
                    offer(
                        channel.id.0.to_string(),
                        written.clone(),
                        written,
                        None,
                        Leading::Icon(Icon::Hash),
                    );
                }
            }
            ParameterType::CommunityId => {
                for community in store.communities() {
                    offer(
                        community.id.0.to_string(),
                        community.name.clone(),
                        community.name.clone(),
                        None,
                        Leading::Picture {
                            name: community.name.clone(),
                            icon: community.icon,
                        },
                    );
                }
            }
            ParameterType::DeploymentHost => {
                let deployments = self.commands.as_ref().map(Deployments::list);
                values.extend(deployment_values(
                    deployments
                        .into_iter()
                        .flatten()
                        .map(|deployment| deployment.domain),
                    token,
                ));
            }
            ParameterType::MessageId
            | ParameterType::AttachmentId
            | ParameterType::React
            | ParameterType::Any
            | ParameterType::Regex
            | ParameterType::Unrecognized => {}
        }
        values
    }

    /// Writes `completion` over the text from where it begins to the caret, and the space after
    /// the caret, with a space after it, remembered as what it names, the caret after the space.
    pub(super) fn pick_command<H: 'static>(
        &mut self,
        completion: Completion,
        window: &mut Window,
        cx: &mut Context<H>,
    ) {
        let rest = &self.written.text[self.caret..];
        let end = self.caret + rest.len() - rest.trim_start().len();
        let start = completion.from;
        self.written = splice(
            &self.written,
            start,
            end,
            &completion.text,
            completion.target,
            " ",
        );
        self.caret = start + completion.text.len() + 1;
        self.commanding.active = 0;
        let text = format!("{} ", completion.text);
        self.input.update(cx, |input, cx| {
            input.set_selected_range(start..end, cx);
            input.replace(text, window, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    /// The rows of the list for `completions`, each with what picks it.
    pub(super) fn command_rows(&self, completions: &CommandCompletions, cx: &App) -> Vec<Row> {
        let theme = cx.theme();
        completions
            .shown
            .iter()
            .map(|completion| {
                let leading = match &completion.leading {
                    Leading::Picture { name, icon } => {
                        avatar(name, *icon, AvatarSize::Xs, &self.sync, cx)
                    }
                    Leading::Icon(icon) => Glyph::new(*icon)
                        .small()
                        .text_color(theme.muted_foreground)
                        .into_any_element(),
                };
                Row {
                    label: completion.label.clone(),
                    detail: completion.detail.clone(),
                    description: completion.description.clone(),
                    leading,
                    chosen: Chosen::Command(completion.clone()),
                }
            })
            .collect()
    }

    /// The command's form, the parameter at the caret marked, with what it takes and does, and
    /// whether the value typed fits: a group read whole, since the box it describes cannot name
    /// a description of its own.
    pub(super) fn command_hint(&self, hint: &Hint, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let form = h_flex()
            .flex_wrap()
            .gap_x_1()
            .code_font(cx)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .text_color(theme.foreground)
                    .child(format!("/{}", hint.command)),
            )
            .children(hint.parameters.iter().map(|(written, marked)| {
                div()
                    .when(*marked, |part| {
                        part.px_0p5()
                            .rounded_sm()
                            .bg(theme.selection)
                            .text_color(theme.primary_hover)
                    })
                    .child(written.clone())
            }));
        let what = h_flex()
            .flex_wrap()
            .gap_x_1()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(hint.name.clone()),
            )
            .when(hint.optional, |line| {
                line.child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(format!("({})", tr::commands::optional())),
                )
            })
            .children(hint.takes.clone().map(|takes| {
                div()
                    .text_color(theme.muted_foreground)
                    .child(format!("· {takes}"))
            }));
        v_flex()
            .id("command-form")
            .role(Role::Group)
            .aria_label(hint.spoken())
            .gap_0p5()
            .px_2()
            .py_1p5()
            .text_sm()
            .child(form)
            .child(what)
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(hint.description.clone()),
            )
            .when(!hint.fits, |hint_box| {
                hint_box.child(
                    div()
                        .id("command-does-not-fit")
                        .text_color(theme.danger)
                        .child(tr::commands::does_not_fit(&hint.name))
                        .test_support(),
                )
            })
            .test_support()
            .into_any_element()
    }
}

impl Composer {
    /// What sending the text is to do. A command line is read against the channel's commands,
    /// which are read first where they are not held, sending again once they are; a line two
    /// bots answer is refused, as is scheduling a command.
    pub(super) fn command_to_send(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Sending {
        let line = trim_picked(&self.field.written);
        if !line.text.starts_with('/') {
            return Sending::Message;
        }
        let held = self.sync.store().commands(self.channel).is_some();
        if !held && !self.field.commanding.asked_on_send {
            self.field.commanding.asked_on_send = true;
            self.sending = true;
            let load = self.sync.load_commands(self.channel);
            cx.spawn_in(window, async move |composer, cx| {
                // Where they cannot be read, the line is sent as a message.
                if let Err(error) = load.await {
                    log::info!("reading the channel's commands to send a line failed: {error}");
                }
                let _ = composer.update_in(cx, |composer, window, cx| {
                    composer.sending = false;
                    composer.send(window, cx);
                });
            })
            .detach();
            return Sending::Stop;
        }
        self.field.commanding.asked_on_send = false;
        let store = self.sync.store();
        let lists = store.commands(self.channel).unwrap_or_default();
        let offered = offered_commands(lists);
        let username_of = |bot: UserId| {
            store
                .user(bot)
                .map(|user| aspen_client_core::identity::username(user).to_owned())
        };
        let refusal = match prepare(&line, &offered, username_of) {
            Prepared::Message => return Sending::Message,
            Prepared::Refused(reason) => reason,
            Prepared::Command { .. } if self.scheduled_for.is_some() => {
                tr::scheduled::no_commands()
            }
            Prepared::Command {
                bot,
                command,
                arguments_at,
            } => {
                let to_invoke = ToInvoke {
                    bot,
                    command: command.clone(),
                    arguments_at,
                    community: self.field.community(&store),
                    line,
                };
                return Sending::Command(Box::new(to_invoke));
            }
        };
        drop(store);
        self.error = Some(refusal);
        cx.notify();
        Sending::Stop
    }
}

/// The bots' commands whose names begin with `query`, each written as a pick puts it: with its
/// bot's tag where another bot answers to the same name.
fn commands_named(
    store: &RecordStore,
    offered: &[aspen_client_core::composer::commands::Offered<'_>],
    query: &str,
) -> Vec<Completion> {
    let typed = query.to_lowercase();
    let locale = i18n::shown().locale;
    offered
        .iter()
        .filter(|o| o.command.name.to_lowercase().starts_with(&typed))
        .map(|o| {
            let shared = offered
                .iter()
                .filter(|other| same_name(&other.command.name, &o.command.name))
                .count();
            let bot = store.user(o.bot);
            let tag = match (shared, bot) {
                (1, _) => String::new(),
                (_, Some(bot)) => format!(" @{}", aspen_client_core::identity::username(bot)),
                (_, None) => format!(" <@{}>", o.bot.0),
            };
            let called = bot.map_or_else(tr::unknown_user, |bot| shown_name(bot).to_owned());
            Completion {
                text: format!("/{}{tag}", o.command.name.as_str()),
                from: 0,
                label: format!("/{}", o.command.name.as_str()),
                detail: Some(called.clone()),
                description: Some(
                    describe(&o.command.description, &o.command.descriptions, &locale).to_owned(),
                ),
                leading: Leading::Picture {
                    name: called,
                    icon: bot.and_then(|bot| bot.icon),
                },
                target: None,
            }
        })
        .collect()
}

/// The value of a parameter named by `name`, written as `written`, offered where either holds
/// `query` (already lowered): picked, it is remembered as what `id` names, of `kind`.
#[allow(clippy::too_many_arguments)]
fn offered(
    query: &str,
    token: &Token,
    kind: PickKind,
    id: String,
    written: String,
    name: String,
    detail: Option<String>,
    leading: Leading,
) -> Option<Completion> {
    (name.to_lowercase().contains(query) || written.to_lowercase().contains(query)).then(|| {
        Completion {
            text: quote_argument(&written),
            from: token.start,
            label: name,
            detail,
            description: None,
            leading,
            target: Some(PickTarget { kind, id }),
        }
    })
}

/// The account's other deployments offered for the word `token` of a `deploymentHost`
/// parameter (`useCommandLine`'s `deployments`): each named and written by its domain, which is
/// also what picking it sends, since no two deployments share one.
fn deployment_values(domains: impl IntoIterator<Item = String>, token: &Token) -> Vec<Completion> {
    let query = unprefixed(&token.value).to_lowercase();
    domains
        .into_iter()
        .filter_map(|domain| {
            offered(
                &query,
                token,
                PickKind::Deployment,
                domain.clone(),
                domain.clone(),
                domain,
                None,
                Leading::Icon(Icon::Globe),
            )
        })
        .collect()
}

/// A word naming something without its `@` or `#`.
fn unprefixed(word: &str) -> &str {
    word.strip_prefix(['@', '#']).unwrap_or(word)
}

#[cfg(test)]
mod tests {
    use super::{Leading, deployment_values};
    use crate::icons::Icon;
    use aspen_client_core::composer::commands::Token;
    use aspen_client_core::composer::picks::{PickKind, PickTarget};

    fn word(value: &str) -> Token {
        Token {
            value: value.to_owned(),
            start: 7,
            end: 7 + value.len(),
        }
    }

    #[test]
    fn deployments_are_offered_by_domain_and_picked_as_it() {
        let domains = || ["chat.example".to_owned(), "other.example:8443".to_owned()];
        let offered = deployment_values(domains(), &word("OTHER"));
        let [only] = offered.as_slice() else {
            panic!("one deployment holds the word, not {}", offered.len());
        };
        assert_eq!(only.text, "other.example:8443");
        assert_eq!(only.from, 7);
        assert_eq!(only.label, "other.example:8443");
        assert!(matches!(only.leading, Leading::Icon(Icon::Globe)));
        assert_eq!(
            only.target,
            Some(PickTarget {
                kind: PickKind::Deployment,
                id: "other.example:8443".to_owned(),
            })
        );
        assert_eq!(deployment_values(domains(), &word("")).len(), 2);
        assert!(deployment_values(domains(), &word("elsewhere")).is_empty());
    }
}
