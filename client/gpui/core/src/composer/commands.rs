//! Bots' commands in the message box (`commandLine.ts`, `pattern.ts`): `/name`, then optionally
//! a tag of the bot meant where several answer to the name, then the arguments in order. An
//! argument holding whitespace or a quote is quoted (`"for luck"`, with `\"` and `\\` inside), as
//! the server writes it back; the last parameter, when it takes any text, takes the rest of the
//! line as written. Files are not typed: an `attachmentId` parameter takes the files attached to
//! the message, in order.
//!
//! Offsets are UTF-8 bytes, as the box's own and its picks' are (`picks`); whitespace is
//! Unicode's `White_Space`.

use super::picks::{PickKind, PickedText};
use crate::i18n::{self, ListPart, tr};
use crate::store::RecordStore;
use aspen_client_api::{BotCommands, Command, Invocation, Parameter, ParameterType};
use aspen_wire::{AttachmentId, CommunityId, UserId};
use std::collections::VecDeque;
use uuid::Uuid;

/// What a pattern's compiled program may use, in bytes: the server's `PATTERN_SIZE_LIMIT`
/// (`app::bot_command::pattern`), so a pattern the server compiles compiles here too.
const PATTERN_SIZE_LIMIT: usize = 2 << 20;

/// A `regex` parameter's pattern, compiled to match a value whole, as the server matches it
/// (`pattern::published`): the same engine, so a published pattern means here exactly what it
/// means there. `None` for one that does not compile. Which patterns a bot may publish is the
/// server's to decide (`pattern::check`); a client only ever reads published ones.
pub fn compile_pattern(pattern: &str) -> Option<regex::Regex> {
    regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
        .size_limit(PATTERN_SIZE_LIMIT)
        .dfa_size_limit(PATTERN_SIZE_LIMIT)
        .build()
        .ok()
}

/// Whether `value` matches a `regex` parameter's pattern whole, as the server will check it; a
/// pattern that does not compile here is left to the server.
pub fn matches_pattern(pattern: &str, value: &str) -> bool {
    compile_pattern(pattern).is_none_or(|compiled| compiled.is_match(value))
}

/// One command a bot in the channel answers.
#[derive(Debug, Clone, Copy)]
pub struct Offered<'a> {
    pub bot: UserId,
    pub command: &'a Command,
}

/// Every bot's commands, one entry per command, in the order the deployment lists them: by bot
/// id, then as each bot published them.
pub fn offered_commands(lists: &[BotCommands]) -> Vec<Offered<'_>> {
    lists
        .iter()
        .flat_map(|list| {
            list.commands.iter().map(|command| Offered {
                bot: list.bot,
                command,
            })
        })
        .collect()
}

/// Names compare by their lowercase forms, as the server keeps them unique
/// (`app::bot_command`), and nothing else folded together.
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The command's name being typed: the draft's first word after `/`, while the caret is still
/// in it.
pub fn command_name_at(draft: &str, caret: usize) -> Option<&str> {
    let typed = draft.get(..caret)?.strip_prefix('/')?;
    (!typed.contains(char::is_whitespace)).then_some(typed)
}

/// A word of a command line: what it says, and where it stands in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub value: String,
    pub start: usize,
    pub end: usize,
}

/// The words of `text` from `from` on, split at whitespace outside quotes. A quote left open
/// runs to the end, so a word being typed reads as one.
pub fn tokenize(text: &str, from: usize) -> Vec<Token> {
    let mut tokens = Vec::new();
    let Some(rest) = text.get(from..) else {
        return tokens;
    };
    let mut chars = rest.char_indices().map(|(at, c)| (at + from, c)).peekable();
    loop {
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let Some(&(start, first)) = chars.peek() else {
            break;
        };
        let mut value = String::new();
        let end = if first == '"' {
            chars.next();
            loop {
                match chars.next() {
                    None => break text.len(),
                    Some((at, '"')) => break at + 1,
                    Some((_, '\\')) => match chars.next_if(|(_, c)| *c == '"' || *c == '\\') {
                        Some((_, escaped)) => value.push(escaped),
                        None => value.push('\\'),
                    },
                    Some((_, c)) => value.push(c),
                }
            }
        } else {
            while let Some((_, c)) = chars.next_if(|(_, c)| !c.is_whitespace()) {
                value.push(c);
            }
            chars.peek().map_or(text.len(), |(at, _)| *at)
        };
        tokens.push(Token { value, start, end });
    }
    tokens
}

/// A value as a command line writes it: quoted where it holds whitespace or a quote, or is
/// empty.
pub fn quote_argument(value: &str) -> String {
    if !value.is_empty() && !value.contains(|c: char| c.is_whitespace() || c == '"') {
        return value.to_owned();
    }
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The parameters typed on the line, which is every one but those files fill.
pub fn typed_parameters(command: &Command) -> Vec<&Parameter> {
    command
        .parameters
        .iter()
        .flatten()
        .filter(|parameter| parameter.type_ != ParameterType::AttachmentId)
        .collect()
}

/// What a draft beginning with `/` asks for.
#[derive(Debug, Clone)]
pub enum CommandLine<'a> {
    Unknown {
        name: String,
    },
    /// Several bots answer to the name and the line tags none of them.
    Ambiguous {
        name: String,
        bots: Vec<UserId>,
    },
    Command {
        bot: UserId,
        command: &'a Command,
        /// Where the arguments begin: after the name, or after the bot's tag.
        arguments_at: usize,
    },
}

/// A user's tag as the server writes one, `<@id>`.
fn tagged_user(text: &str) -> Option<Uuid> {
    bare_id(text.strip_prefix("<@")?.strip_suffix('>')?)
}

/// A role's tag as the server writes one, `<@&id>`.
fn tagged_role(text: &str) -> Option<Uuid> {
    bare_id(text.strip_prefix("<@&")?.strip_suffix('>')?)
}

/// The command a draft names, or `None` when it does not begin with `/`. `username_of` gives a
/// bot's username, which a tag after the name (`@name`, or `<@id>`) is matched against.
pub fn read_command_line<'a>(
    draft: &str,
    offered: &[Offered<'a>],
    username_of: impl Fn(UserId) -> Option<String>,
) -> Option<CommandLine<'a>> {
    if !draft.starts_with('/') {
        return None;
    }
    let mut words = tokenize(draft, 1).into_iter();
    let Some(first) = words.next().filter(|first| first.start == 1) else {
        return Some(CommandLine::Unknown {
            name: String::new(),
        });
    };
    let name = first.value;
    let answering: Vec<&Offered<'a>> = offered
        .iter()
        .filter(|o| same_name(&o.command.name, &name))
        .collect();
    if answering.is_empty() {
        return Some(CommandLine::Unknown { name });
    }
    if let Some(second) = words.next() {
        let tag = second.value.as_str();
        let tagged = answering.iter().find(|o| {
            tagged_user(tag) == Some(o.bot.0)
                || tag.strip_prefix('@').is_some_and(|written| {
                    username_of(o.bot).is_some_and(|username| same_name(&username, written))
                })
        });
        if let Some(tagged) = tagged {
            return Some(CommandLine::Command {
                bot: tagged.bot,
                command: tagged.command,
                arguments_at: second.end,
            });
        }
    }
    match answering.as_slice() {
        [only] => Some(CommandLine::Command {
            bot: only.bot,
            command: only.command,
            arguments_at: first.end,
        }),
        _ => Some(CommandLine::Ambiguous {
            name,
            bots: answering.iter().map(|o| o.bot).collect(),
        }),
    }
}

/// The typed arguments, one per typed parameter given, or more of them than there are
/// parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitArguments {
    Values(Vec<String>),
    TooMany,
}

/// The arguments written after a command, one per typed parameter in order. The last, when it
/// takes any text, takes the rest of the line as written, unquoted only when that is a single
/// quoted word.
pub fn split_arguments(text: &str, from: usize, command: &Command) -> SplitArguments {
    let parameters = typed_parameters(command);
    let tokens = tokenize(text, from);
    let takes_rest = parameters
        .last()
        .is_some_and(|last| last.type_ == ParameterType::Any);
    if takes_rest && tokens.len() >= parameters.len() {
        let (head, rest) = tokens.split_at(parameters.len() - 1);
        let whole = match rest {
            [only] => only.value.clone(),
            [first, ..] => text[first.start..].trim().to_owned(),
            [] => String::new(),
        };
        let mut values: Vec<String> = head.iter().map(|t| t.value.clone()).collect();
        values.push(whole);
        return SplitArguments::Values(values);
    }
    if tokens.len() > parameters.len() {
        return SplitArguments::TooMany;
    }
    SplitArguments::Values(tokens.into_iter().map(|t| t.value).collect())
}

/// The typed parameter the caret is in, by its place among them, and the word typed for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterAt {
    pub index: usize,
    /// Empty, at the caret, between words.
    pub token: Token,
}

/// Which typed parameter the caret is in, and the word it is typing, for hints and
/// suggestions. `None` past the last parameter, or while the caret is before the arguments.
pub fn parameter_at(
    text: &str,
    from: usize,
    caret: usize,
    command: &Command,
) -> Option<ParameterAt> {
    if caret < from {
        return None;
    }
    let parameters = typed_parameters(command);
    let mut tokens = tokenize(text.get(..caret)?, from);
    let in_word = caret > from && tokens.last().is_some_and(|last| last.end == caret);
    let (index, token) = if in_word {
        let token = tokens.pop()?;
        (tokens.len(), token)
    } else {
        let empty = Token {
            value: String::new(),
            start: caret,
            end: caret,
        };
        (tokens.len(), empty)
    };
    let last = parameters.len().checked_sub(1)?;
    if index > last {
        // Everything past the last parameter is still its value when it takes any text.
        return (parameters[last].type_ == ParameterType::Any)
            .then_some(ParameterAt { index: last, token });
    }
    Some(ParameterAt { index, token })
}

/// An id as ids are written, hyphenated.
fn bare_id(value: &str) -> Option<Uuid> {
    // Of the forms `uuid` reads, only the hyphenated one is 36 characters long.
    (value.len() == 36)
        .then(|| Uuid::try_parse(value).ok())
        .flatten()
}

/// Whether `value` is a bare id, as ids are written.
pub fn is_id(value: &str) -> bool {
    bare_id(value.trim()).is_some()
}

/// A message's link or bare id, as the message it names: a link's path names it after a
/// `messages` segment.
pub fn message_id_in(value: &str) -> Option<Uuid> {
    let value = value.trim();
    if let Some(id) = bare_id(value) {
        return Some(id);
    }
    let link = url::Url::parse(value).ok()?;
    let segments: Vec<&str> = link.path_segments()?.collect();
    segments
        .windows(2)
        .find(|pair| pair[0] == "messages")
        .and_then(|pair| bare_id(pair[1]))
}

/// A description in the reader's language where the bot gave one (`describe`): the locale
/// whole, then its language alone, which is its first subtag, then the bot's own. Where several
/// tags fit, the first by code point is taken, the order the deployment writes them in and the
/// TypeScript client reads them in. `spec/command_description_vectors.json` holds both clients
/// to it.
pub fn describe<'a>(
    description: &'a str,
    descriptions: &'a std::collections::HashMap<String, String>,
    locale: &str,
) -> &'a str {
    let mut written: Vec<(&'a String, &'a String)> = descriptions.iter().collect();
    written.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let language_of = |tag: &str| {
        tag.split('-')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let language = language_of(locale);
    written
        .iter()
        .find(|(tag, _)| tag.eq_ignore_ascii_case(locale))
        .or_else(|| written.iter().find(|(tag, _)| language_of(tag) == language))
        .map_or(description, |(_, text)| text.as_str())
}

/// What a value of a parameter of `type_` is picked as, where values are picked by name.
pub fn picked_as(type_: ParameterType) -> Option<PickKind> {
    match type_ {
        ParameterType::UserId => Some(PickKind::User),
        ParameterType::RoleId => Some(PickKind::Role),
        ParameterType::ChannelId => Some(PickKind::Channel),
        ParameterType::CommunityId => Some(PickKind::Community),
        ParameterType::DeploymentHost => Some(PickKind::Deployment),
        ParameterType::MessageId
        | ParameterType::AttachmentId
        | ParameterType::React
        | ParameterType::Any
        | ParameterType::Regex
        | ParameterType::Unrecognized => None,
    }
}

/// What a parameter of `type_` takes, said to the person typing it; `None` for a type this
/// build does not know.
pub fn takes(type_: ParameterType) -> Option<String> {
    Some(match type_ {
        ParameterType::UserId => tr::commands::takes::user_id(),
        ParameterType::ChannelId => tr::commands::takes::channel_id(),
        ParameterType::MessageId => tr::commands::takes::message_id(),
        ParameterType::CommunityId => tr::commands::takes::community_id(),
        ParameterType::RoleId => tr::commands::takes::role_id(),
        ParameterType::AttachmentId => tr::commands::takes::attachment_id(),
        ParameterType::DeploymentHost => tr::commands::takes::deployment_host(),
        ParameterType::React => tr::commands::takes::react(),
        ParameterType::Any => tr::commands::takes::any(),
        ParameterType::Regex => tr::commands::takes::regex(),
        ParameterType::Unrecognized => return None,
    })
}

/// What sending the box's text comes to.
#[derive(Debug, Clone)]
pub enum Prepared<'a> {
    /// It names no command here, and is sent as a message.
    Message,
    /// It cannot be sent as it stands, for this reason.
    Refused(String),
    /// It invokes `command` of `bot`, its arguments written from `arguments_at` on
    /// ([`invocation`]).
    Command {
        bot: UserId,
        command: &'a Command,
        arguments_at: usize,
    },
}

/// What sending `written`, the box's text trimmed as it is sent, comes to: a message where it is
/// not a command of a bot here, a command where it is, or why it cannot be sent as it stands.
pub fn prepare<'a>(
    written: &PickedText,
    offered: &[Offered<'a>],
    username_of: impl Fn(UserId) -> Option<String>,
) -> Prepared<'a> {
    match read_command_line(&written.text, offered, &username_of) {
        None | Some(CommandLine::Unknown { .. }) => Prepared::Message,
        Some(CommandLine::Ambiguous { name, bots }) => {
            Prepared::Refused(ambiguity(&name, &bots, &username_of))
        }
        Some(CommandLine::Command {
            bot,
            command,
            arguments_at,
        }) => Prepared::Command {
            bot,
            command,
            arguments_at,
        },
    }
}

/// The invocation of `command` of `bot` that `written` makes, its arguments written from
/// `arguments_at` on, as ids where the server takes ids. `attachments` are the files going with
/// it, which its file parameters take in order. A picked value is sent as the id of what was
/// picked, whatever else shares its name; `resolve` reads one typed by hand ([`resolve_typed`]).
pub fn invocation(
    written: &PickedText,
    bot: UserId,
    command: &Command,
    arguments_at: usize,
    attachments: &[AttachmentId],
    resolve: impl Fn(ParameterType, &str) -> String,
) -> Invocation {
    let text = written.text.as_str();
    // Each value but a last one taking the rest of the line is one word, in order, which is
    // where a pick stands.
    let words = tokenize(text, arguments_at);
    // More arguments than parameters go as they are, for the server to say how many it takes.
    let mut typed: VecDeque<String> = match split_arguments(text, arguments_at, command) {
        SplitArguments::Values(values) => values.into(),
        SplitArguments::TooMany => words.iter().map(|t| t.value.clone()).collect(),
    };
    let mut words = words.iter();
    let mut files = attachments.iter();
    let mut arguments = Vec::new();
    for parameter in command.parameters.iter().flatten() {
        if parameter.type_ == ParameterType::AttachmentId {
            let Some(file) = files.next() else {
                break;
            };
            arguments.push(file.0.to_string());
            continue;
        }
        let Some(value) = typed.pop_front() else {
            break;
        };
        let word = words.next();
        let picked = word
            .zip(picked_as(parameter.type_))
            .and_then(|(word, kind)| {
                written.picks.iter().find(|pick| {
                    pick.start == word.start && pick.end == word.end && pick.target.kind == kind
                })
            });
        arguments.push(match picked {
            Some(pick) => pick.target.id.clone(),
            None => resolve(parameter.type_, &value),
        });
    }
    arguments.extend(typed);
    Invocation {
        bot,
        name: command.name.to_string(),
        arguments: Some(arguments),
        attachments: Some(attachments.to_vec()),
    }
}

/// Why a line naming a command several bots answer, tagging none, is not sent: it names them,
/// and how to say which is meant.
fn ambiguity(
    name: &str,
    bots: &[UserId],
    username_of: impl Fn(UserId) -> Option<String>,
) -> String {
    let handles: Vec<String> = bots
        .iter()
        .map(|bot| {
            format!(
                "@{}",
                username_of(*bot).unwrap_or_else(|| bot.0.to_string())
            )
        })
        .collect();
    let listed: String = i18n::list_parts(handles.len())
        .into_iter()
        .map(|part| match part {
            ListPart::Item(at) => handles[at].clone(),
            ListPart::Words(words) => words,
        })
        .collect();
    let example = bots
        .first()
        .and_then(|bot| username_of(*bot))
        .unwrap_or_default();
    tr::commands::ambiguous(name, listed, example)
}

/// A value of a parameter of `type_` typed by hand, as the server reads it: a name known here as
/// its id, where the box is in `community`.
pub fn resolve_typed(
    store: &RecordStore,
    community: Option<CommunityId>,
    type_: ParameterType,
    value: &str,
) -> String {
    let trimmed = value.trim();
    let found = match type_ {
        ParameterType::UserId => tagged_user(trimmed).or_else(|| {
            let name = trimmed.strip_prefix('@')?;
            store.user_named(name).map(|user| user.id.0)
        }),
        ParameterType::RoleId => tagged_role(trimmed).or_else(|| {
            store
                .roles(community?)
                .into_iter()
                .find(|role| {
                    same_name(&format!("@{}", role.name), trimmed) || same_name(&role.name, trimmed)
                })
                .map(|role| role.id.0)
        }),
        ParameterType::ChannelId => bare_id(trimmed).or_else(|| {
            store
                .channels(community?)
                .into_iter()
                .find(|channel| {
                    same_name(&format!("#{}", channel.name), trimmed)
                        || same_name(&channel.name, trimmed)
                })
                .map(|channel| channel.id.0)
        }),
        ParameterType::CommunityId => store
            .communities()
            .into_iter()
            .find(|community| same_name(&community.name, trimmed))
            .map(|community| community.id.0),
        ParameterType::MessageId => message_id_in(trimmed),
        ParameterType::AttachmentId
        | ParameterType::DeploymentHost
        | ParameterType::React
        | ParameterType::Any
        | ParameterType::Regex
        | ParameterType::Unrecognized => return value.to_owned(),
    };
    found.map_or_else(|| trimmed.to_owned(), |id| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::picks::{PickTarget, Picked};
    use serde_json::json;

    const DICEBOT: &str = "0190a0d0-0000-7000-8000-000000000001";
    const MODBOT: &str = "0190a0d0-0000-7000-8000-000000000002";

    fn user(id: &str) -> UserId {
        UserId(id.parse().unwrap())
    }

    fn command(value: serde_json::Value) -> Command {
        serde_json::from_value(value).unwrap()
    }

    fn roll() -> Command {
        command(json!({
            "name": "roll",
            "description": "Rolls dice",
            "parameters": [
                { "name": "dice", "description": "Like 2d6", "type": "regex",
                  "pattern": "[0-9]+d[0-9]+" },
                { "name": "note", "description": "Why", "type": "any", "optional": true },
            ],
        }))
    }

    fn kick(description: &str) -> Command {
        command(json!({
            "name": "kick",
            "description": description,
            "parameters": [
                { "name": "who", "description": "Whom", "type": "userId" },
                { "name": "proof", "description": "A file", "type": "attachmentId",
                  "optional": true },
                { "name": "reason", "description": "Why", "type": "regex", "pattern": "\\w+",
                  "optional": true },
            ],
        }))
    }

    fn lists() -> Vec<BotCommands> {
        vec![
            BotCommands {
                bot: user(DICEBOT),
                commands: vec![roll(), kick("Removes someone")],
            },
            BotCommands {
                bot: user(MODBOT),
                commands: vec![kick("Kicks")],
            },
        ]
    }

    fn username_of(bot: UserId) -> Option<String> {
        if bot == user(DICEBOT) {
            Some("Dice".into())
        } else if bot == user(MODBOT) {
            Some("Mod".into())
        } else {
            None
        }
    }

    fn values(tokens: Vec<Token>) -> Vec<String> {
        tokens.into_iter().map(|t| t.value).collect()
    }

    #[test]
    fn reads_the_name_being_typed_only_while_the_caret_is_in_the_first_word() {
        assert_eq!(command_name_at("/ro", 3), Some("ro"));
        assert_eq!(command_name_at("/", 1), Some(""));
        assert_eq!(command_name_at("/roll 2d6", 9), None);
        assert_eq!(command_name_at("hi /ro", 6), None);
    }

    #[test]
    fn splits_words_at_whitespace_outside_quotes_reading_escapes_inside_them() {
        assert_eq!(
            values(tokenize(r#"a "b c" "d \" e" f\g"#, 0)),
            ["a", "b c", "d \" e", "f\\g"]
        );
        assert_eq!(values(tokenize(r#"x "open quote"#, 0)), ["x", "open quote"]);
        // Offsets are bytes, past text of any length in UTF-8.
        let tokens = tokenize("/roll été 夏", 5);
        assert_eq!(
            tokens,
            [
                Token {
                    value: "été".into(),
                    start: 6,
                    end: 11
                },
                Token {
                    value: "夏".into(),
                    start: 12,
                    end: 15
                },
            ]
        );
    }

    #[test]
    fn quotes_what_would_split_as_the_server_writes_it() {
        assert_eq!(quote_argument("2d6"), "2d6");
        assert_eq!(quote_argument("for luck"), r#""for luck""#);
        assert_eq!(quote_argument(r#"a "b""#), r#""a \"b\"""#);
        assert_eq!(quote_argument(""), r#""""#);
    }

    #[test]
    fn names_the_one_bot_that_answers_or_asks_which_when_several_do() {
        let lists = lists();
        let offered = offered_commands(&lists);
        let read = |draft| read_command_line(draft, &offered, username_of);
        assert!(read("hello").is_none());
        let Some(CommandLine::Command {
            bot, arguments_at, ..
        }) = read("/ROLL 2d6")
        else {
            panic!("a command");
        };
        assert_eq!((bot, arguments_at), (user(DICEBOT), 5));
        let Some(CommandLine::Ambiguous { name, bots }) = read("/kick @x") else {
            panic!("ambiguous");
        };
        assert_eq!(name, "kick");
        assert_eq!(bots, [user(DICEBOT), user(MODBOT)]);
        let Some(CommandLine::Command {
            bot, arguments_at, ..
        }) = read("/kick @mod @x")
        else {
            panic!("a command");
        };
        assert_eq!((bot, arguments_at), (user(MODBOT), 10));
        let tagged = format!("/kick <@{MODBOT}> @x");
        let Some(CommandLine::Command { bot, .. }) = read(&tagged) else {
            panic!("a command");
        };
        assert_eq!(bot, user(MODBOT));
        assert!(matches!(read("/nope"), Some(CommandLine::Unknown { name }) if name == "nope"));
        assert!(matches!(read("/ roll"), Some(CommandLine::Unknown { name }) if name.is_empty()));
    }

    #[test]
    fn gives_the_last_parameter_that_takes_any_text_the_rest_of_the_line() {
        let roll = roll();
        assert_eq!(
            split_arguments("/roll 2d6  for  luck ", 5, &roll),
            SplitArguments::Values(vec!["2d6".into(), "for  luck".into()])
        );
        assert_eq!(
            split_arguments(r#"/roll 2d6 "for luck""#, 5, &roll),
            SplitArguments::Values(vec!["2d6".into(), "for luck".into()])
        );
        assert_eq!(
            split_arguments("/roll", 5, &roll),
            SplitArguments::Values(vec![])
        );
    }

    #[test]
    fn refuses_more_arguments_than_parameters_leaving_files_out_of_the_count() {
        let kick = kick("Kicks");
        assert_eq!(
            split_arguments("/kick a b", 5, &kick),
            SplitArguments::Values(vec!["a".into(), "b".into()])
        );
        assert_eq!(
            split_arguments("/kick a b c", 5, &kick),
            SplitArguments::TooMany
        );
    }

    #[test]
    fn finds_the_parameter_at_the_caret() {
        let (roll, kick) = (roll(), kick("Kicks"));
        let at = |text: &str, caret, command| parameter_at(text, 5, caret, command);
        let first = at("/roll ", 6, &roll).unwrap();
        assert_eq!((first.index, first.token.value.as_str()), (0, ""));
        let typing = at("/roll 2d", 8, &roll).unwrap();
        assert_eq!((typing.index, typing.token.value.as_str()), (0, "2d"));
        assert_eq!(at("/roll 2d6 for", 13, &roll).unwrap().index, 1);
        assert_eq!(at("/roll 2d6 for luck", 18, &roll).unwrap().index, 1);
        assert_eq!(at("/kick a b ", 10, &kick), None);
        assert_eq!(at("/roll", 3, &roll), None);
        let none = command(json!({ "name": "ping", "description": "Pings" }));
        assert_eq!(at("/ping ", 6, &none), None);
    }

    #[test]
    fn reads_a_message_from_its_link_or_its_id() {
        let id = "01a0da3e-2af4-7060-87e8-74700d1bb926";
        let expected = Some(id.parse().unwrap());
        assert_eq!(
            message_id_in(&format!("http://x/communities/a/channels/b/messages/{id}")),
            expected
        );
        assert_eq!(
            message_id_in(&format!("https://x/messages/{id}?around=1#m")),
            expected
        );
        assert_eq!(message_id_in(&id.to_uppercase()), expected);
        assert_eq!(message_id_in("not a link"), None);
        assert_eq!(message_id_in("https://x/messages/not-an-id"), None);
        assert!(is_id(id));
        assert!(!is_id(&id.replace('-', "")));
    }

    /// The description each reader is shown is the TypeScript client's.
    #[test]
    fn describes_in_the_readers_language_as_the_vectors_say() {
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            locale: String,
            descriptions: std::collections::HashMap<String, String>,
            shown: String,
        }
        #[derive(serde::Deserialize)]
        struct File {
            vectors: Vec<Case>,
            own: String,
        }
        let file: File = serde_json::from_str(include_str!(
            "../../../../../spec/command_description_vectors.json"
        ))
        .unwrap();
        assert!(file.vectors.len() >= 9, "the vectors are read");
        let wrong: Vec<String> = file
            .vectors
            .iter()
            .filter_map(|case| {
                let shown = describe(&file.own, &case.descriptions, &case.locale);
                (shown != case.shown).then(|| format!("{}: {shown:?}", case.name))
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn compares_names_by_their_lowercase_forms_as_the_server_does() {
        assert!(same_name("PING", "ping"));
        assert!(same_name("Straße", &"STRAßE".to_lowercase()));
        assert!(same_name("ÉTÉ", "été"));
        assert!(!same_name("ping", "pong"));
        // Full-width letters, a letter composed against the same letter with a combining mark,
        // and a sharp s against two, all of which the server keeps apart.
        assert!(!same_name("ｐｉｎｇ", "ping"));
        assert!(!same_name("caf\u{e9}", "cafe\u{301}"));
        assert!(!same_name("straße", "strasse"));
    }

    #[test]
    fn prepares_a_command_with_picks_as_ids_and_files_in_order() {
        let lists = lists();
        let offered = offered_commands(&lists);
        let picked = "0190a0d0-0000-7000-8000-0000000000aa";
        let text = "/kick @mod @pal because";
        let written = PickedText {
            text: text.into(),
            picks: vec![Picked {
                target: PickTarget {
                    kind: PickKind::User,
                    id: picked.into(),
                },
                start: 11,
                end: 15,
            }],
        };
        let file = AttachmentId("0190a0d0-0000-7000-8000-0000000000ff".parse().unwrap());
        let resolve = |_: ParameterType, value: &str| format!("typed:{value}");
        let invoked = |written: &PickedText, files: &[AttachmentId]| {
            let Prepared::Command {
                bot,
                command,
                arguments_at,
            } = prepare(written, &offered, username_of)
            else {
                panic!("a command");
            };
            invocation(written, bot, command, arguments_at, files, resolve)
        };
        let invoked_with_pick = invoked(&written, &[file]);
        assert_eq!(invoked_with_pick.bot, user(MODBOT));
        assert_eq!(invoked_with_pick.name, "kick");
        assert_eq!(
            invoked_with_pick.arguments.unwrap(),
            [
                picked.to_owned(),
                file.0.to_string(),
                "typed:because".into()
            ]
        );
        // Without the pick, the name typed is resolved; with no file for the file parameter,
        // the rest go as they are, for the server to say what it takes.
        let typed = PickedText {
            text: "/kick @mod @pal because twice".into(),
            picks: Vec::new(),
        };
        assert_eq!(
            invoked(&typed, &[]).arguments.unwrap(),
            ["typed:@pal", "because", "twice"].map(String::from)
        );
        let plain = PickedText {
            text: "/shrug".into(),
            picks: Vec::new(),
        };
        assert!(matches!(
            prepare(&plain, &offered, username_of),
            Prepared::Message
        ));
        let ambiguous = PickedText {
            text: "/kick @pal".into(),
            picks: Vec::new(),
        };
        let Prepared::Refused(reason) = prepare(&ambiguous, &offered, username_of) else {
            panic!("refused");
        };
        assert!(
            reason.contains("@Dice") && reason.contains("@Mod"),
            "{reason}"
        );
    }

    #[derive(serde::Deserialize)]
    struct Vectors {
        accepted: Vec<Accepted>,
        properties: Properties,
    }

    #[derive(serde::Deserialize)]
    struct Accepted {
        pattern: String,
        matches: Vec<String>,
        rejects: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Properties {
        general_categories: Vec<String>,
        binary_properties: Vec<String>,
        scripts: Vec<String>,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!(
            "../../../../../spec/bot_command_pattern_vectors.json"
        ))
        .unwrap()
    }

    /// The vectors' accepted patterns match what the server matches. Their refused ones are the
    /// server's to refuse when a bot publishes them; this engine is the server's, so it reads
    /// every published pattern as the server does, and needs no check of its own.
    #[test]
    fn a_regex_parameters_pattern_matches_the_values_the_server_matches() {
        let mut wrong = Vec::new();
        for Accepted {
            pattern,
            matches,
            rejects,
        } in vectors().accepted
        {
            let Some(compiled) = compile_pattern(&pattern) else {
                wrong.push(format!("{pattern:?} is not read"));
                continue;
            };
            for (values, expected) in [(matches, true), (rejects, false)] {
                for value in values {
                    if compiled.is_match(&value) != expected {
                        wrong.push(format!("{pattern:?} on {value:?} is not {expected}"));
                    }
                }
            }
        }
        assert_eq!(wrong, Vec::<String>::new());
        assert!(matches_pattern("[0-9]+d[0-9]+", "2d6"));
        assert!(!matches_pattern("[0-9]+d[0-9]+", "2d6 "));
        // One that does not compile is left to the server.
        assert!(matches_pattern("(", "anything"));
    }

    #[test]
    fn a_regex_parameters_pattern_compiles_every_property_name_the_server_takes() {
        let Properties {
            general_categories,
            binary_properties,
            scripts,
        } = vectors().properties;
        let patterns = general_categories
            .iter()
            .flat_map(|name| {
                [
                    format!("\\p{{{name}}}"),
                    format!("\\P{{gc={name}}}"),
                    format!("[\\p{{General_Category={name}}}]"),
                ]
            })
            .chain(
                binary_properties
                    .iter()
                    .map(|name| format!("\\p{{{name}}}")),
            )
            .chain(scripts.iter().flat_map(|name| {
                ["Script", "sc", "Script_Extensions", "scx"]
                    .map(|property| format!("\\p{{{property}={name}}}"))
            }));
        let unread: Vec<String> = patterns
            .filter(|pattern| compile_pattern(pattern).is_none())
            .collect();
        assert_eq!(unread, Vec::<String>::new());
    }
}
