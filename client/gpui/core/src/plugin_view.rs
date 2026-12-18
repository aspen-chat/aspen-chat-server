//! The app's side of a plugin's view of a channel (`spec/plugins.md`, Views): what `hello` hands
//! the page, what the page may ask and how each is answered, and what the app tells it after.
//! The TypeScript client's `PluginChannel.tsx`, rule for rule.
//!
//! Nothing here knows what shows the page. Whatever hosts it (the desktop's browser helper, a
//! phone's system web view) hands [`Asked::read`] each message the page posted over its port,
//! posts what [`answer`] gives back over that same port and no other, and posts
//! [`event_message`] and [`theme_message`] over the port current when they happen. Every message
//! to the page carries `aspen: 1`, as every message from it must.

use crate::i18n::{self, Direction};
use crate::identity::username;
use crate::net::{Error, PluginAnswer, PluginRouteCall};
use crate::sync::{PluginEvent, Sync};
use aspen_client_api::{PluginChannelType, PluginInfo};
use aspen_wire::message_enum::{Channel, User};
use aspen_wire::{ChannelId, CommunityId, MessageId, UserId};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The most people one `users` question may name; the rest are not asked after. The TypeScript
/// client reads it, and [`VIEW_FONTS`] and [`THEME_TOKENS`], from `spec/plugin_view_bridge.json`,
/// which a test holds these to.
pub const MAX_USERS_ASKED: usize = 100;

/// Where the web client serves the stylesheet naming every face the app bundles, from the root
/// of the deployment's origin (`viewFonts.ts`). A view's page can reach no stylesheet of the
/// app's, so it is handed this address.
pub const VIEW_FONTS: &str = "view-fonts.css";

/// The tokens whose colours a view is handed, by the names `styles.css` gives them
/// (`--color-<token>`); a view lays each over its page as `--aspen-<token>`.
pub const THEME_TOKENS: [&str; 16] = [
    "surface",
    "surface-raised",
    "surface-sunken",
    "surface-hover",
    "ink",
    "ink-muted",
    "ink-faint",
    "line",
    "accent",
    "accent-strong",
    "accent-soft",
    "accent-contrast",
    "danger",
    "danger-soft",
    "online",
    "away",
];

/// The faces of [`VIEW_FONTS`] that draw what Aspen's own and Noto Sans lack, by the names the
/// stylesheet gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FallbackFaces {
    /// A face for each script, the TypeScript client's `--font-scripts`.
    pub scripts: Vec<String>,
    /// The regional CJK faces in the order the reader's language tries them, its `--font-han`.
    pub han: Vec<String>,
}

/// `families` as CSS lists them.
fn css_families<'a>(
    families: impl IntoIterator<Item = &'a String>,
) -> impl Iterator<Item = String> {
    families.into_iter().map(|family| format!("\"{family}\""))
}

/// The stack a view's text is drawn in, as the TypeScript client's `--font-sans`: the family the
/// person chose, the faces [`VIEW_FONTS`] names, then the system's.
fn sans_stack(chosen: Option<&String>, fallbacks: &FallbackFaces) -> String {
    let own = [
        "Inclusive Sans Variable",
        "Noto Sans Variable",
        "Aspen Noto Color Emoji",
    ];
    css_families(chosen)
        .chain(css_families(&own.map(String::from)))
        .chain(css_families(&fallbacks.scripts))
        .chain(css_families(&fallbacks.han))
        .chain(["ui-sans-serif", "system-ui", "sans-serif"].map(String::from))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The stack a view's code is drawn in, as the TypeScript client's `--font-mono`: the system's
/// monospace faces come before the Noto ones, which are proportional.
fn mono_stack(chosen: Option<&String>, fallbacks: &FallbackFaces) -> String {
    let own = ["Intel One Mono Variable", "Aspen Noto Color Emoji"];
    css_families(chosen)
        .chain(css_families(&own.map(String::from)))
        .chain(["ui-monospace", "SFMono-Regular", "Menlo", "Consolas"].map(String::from))
        .chain(css_families(&["Noto Sans Variable".to_owned()]))
        .chain(css_families(&fallbacks.scripts))
        .chain(css_families(&fallbacks.han))
        .chain(["monospace".to_owned()])
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether the app is drawn light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Light,
    Dark,
}

/// The app's look as a view is handed it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Theme {
    /// Each of [`THEME_TOKENS`], as CSS writes a colour (`rgb(…)`, `rgba(…)`).
    pub colors: BTreeMap<&'static str, String>,
    pub fonts: Fonts,
    pub scheme: Scheme,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fonts {
    pub sans: String,
    pub mono: String,
    /// The address of [`VIEW_FONTS`] on the view's deployment.
    pub stylesheet: String,
    /// The person's own faces drawn now, as files. They can run to megabytes, which this says and
    /// compares too often to carry, so there are none here: the shell holding the view lays the
    /// files over it (`aspen_embed_shell::Face`).
    pub faces: [Value; 0],
}

/// The families the person chose, by the alias each is registered under.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChosenFonts {
    pub text: Option<String>,
    pub code: Option<String>,
}

impl Theme {
    /// The theme of a view of the deployment at `api_base` (an origin, as `Client::base_url`
    /// gives it), drawn in `colors` (by token), `scheme`, and the families `chosen`, then those of
    /// `fallbacks`.
    pub fn new(
        colors: BTreeMap<&'static str, String>,
        scheme: Scheme,
        chosen: &ChosenFonts,
        fallbacks: &FallbackFaces,
        api_base: &str,
    ) -> Theme {
        let stylesheet = url::Url::parse(api_base)
            .and_then(|base| base.join(&format!("/{VIEW_FONTS}")))
            .map(String::from)
            .unwrap_or_default();
        Theme {
            colors,
            fonts: Fonts {
                sans: sans_stack(chosen.text.as_ref(), fallbacks),
                mono: mono_stack(chosen.code.as_ref(), fallbacks),
                stylesheet,
                faces: [],
            },
            scheme,
        }
    }
}

/// A colour as CSS writes a computed one: `rgb(r, g, b)`, or `rgba(r, g, b, a)` when it is not
/// opaque. Each channel is from 0 to 1.
pub fn css_color(red: f32, green: f32, blue: f32, alpha: f32) -> String {
    let channel = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (channel(red), channel(green), channel(blue));
    if alpha >= 1.0 {
        format!("rgb({r}, {g}, {b})")
    } else {
        // Two decimals, as browsers write an alpha, without trailing zeros.
        let alpha = format!("{:.2}", alpha.clamp(0.0, 1.0));
        let alpha = alpha.trim_end_matches('0').trim_end_matches('.');
        format!("rgba({r}, {g}, {b}, {alpha})")
    }
}

/// What `hello` hands a view of `channel` by `plugin`'s `kind`, seen by `me`, on the deployment
/// at `api_base`, in the language shown now.
pub fn context(
    plugin: &PluginInfo,
    kind: &PluginChannelType,
    channel: &Channel,
    me: Option<&User>,
    api_base: &str,
    theme: &Theme,
) -> Value {
    let shown = i18n::shown();
    json!({
        "plugin": plugin.id,
        "view": kind.view,
        "channel": channel.id,
        "channelName": channel.name,
        "community": channel.community,
        "user": me.map(person),
        "locale": shown.locale,
        "dir": match shown.direction {
            Direction::LeftToRight => "ltr",
            Direction::RightToLeft => "rtl",
        },
        "messages": plugin.messages,
        "apiBase": api_base,
        "theme": theme,
    })
}

/// A person as a view is told of them.
fn person(user: &User) -> Value {
    json!({ "id": user.id, "name": username(user), "displayName": user.display_name })
}

/// What a view's page may ask the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// Call the plugin's route as the person. `id` is the page's, echoed in the answer.
    Request {
        id: Option<Value>,
        call: PluginRouteCall,
    },
    /// Name the people of `ids`, at most [`MAX_USERS_ASKED`] of them.
    Users { id: Option<Value>, ids: Vec<UserId> },
    /// Open a channel, at a message when one is named.
    Open {
        channel: ChannelId,
        message: Option<MessageId>,
    },
}

impl Asked {
    /// What `message` asks, when it is something the bridge answers. A message without
    /// `aspen: 1`, of a type the bridge does not know, or lacking what its type needs asks
    /// nothing.
    pub fn read(message: &Value) -> Option<Asked> {
        let message = message.as_object()?;
        if message.get("aspen") != Some(&json!(1)) {
            return None;
        }
        let text = |name: &str| message.get(name).and_then(Value::as_str);
        let id = message.get("id").cloned();
        match text("type")? {
            "request" => Some(Asked::Request {
                id,
                call: PluginRouteCall {
                    method: text("method")?.to_owned(),
                    path: text("path")?.to_owned(),
                    query: text("query").map(str::to_owned),
                    body: text("body").map(str::to_owned),
                    content_type: None,
                },
            }),
            "users" => {
                let ids = message.get("ids")?.as_array()?;
                let ids: Vec<&str> = ids.iter().map(Value::as_str).collect::<Option<_>>()?;
                // One that names no one by its form is asked after as any unknown id is, and
                // answered the same way: not at all.
                let ids = ids
                    .into_iter()
                    .take(MAX_USERS_ASKED)
                    .filter_map(|id| serde_json::from_value(json!(id)).ok())
                    .collect();
                Some(Asked::Users { id, ids })
            }
            "open" => Some(Asked::Open {
                channel: serde_json::from_value(json!(text("channel")?)).ok()?,
                message: text("message").and_then(|id| serde_json::from_value(json!(id)).ok()),
            }),
            _ => None,
        }
    }
}

/// What the app does with what a view asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Post this over the port it was asked on, if that port is still the view's.
    Reply(Value),
    /// Go to `channel` (in `community`, `None` for a DM), at `message` when one is named.
    Open {
        channel: ChannelId,
        community: Option<CommunityId>,
        message: Option<MessageId>,
    },
    /// Nothing: the channel to open is not one the person holds.
    Nothing,
}

/// Answers what a view of `plugin` asked, as the person signed in to `sync`'s deployment.
pub async fn answer(sync: Sync, plugin: String, asked: Asked) -> Answer {
    match asked {
        Asked::Request { id, call } => {
            let answered = sync.client().plugin_route(&plugin, call).await;
            Answer::Reply(response_message(id, answered))
        }
        Asked::Users { id, ids } => {
            let users = match sync.load_users(&ids).await {
                Ok(users) => users,
                // The question has no failure to answer with: it is answered with whoever is
                // known, as for an id that names no one, and the page may ask again.
                Err(error) => {
                    log::warn!("naming people for a plugin's view failed: {error:?}");
                    let store = sync.store();
                    ids.iter().map(|id| store.user(*id).cloned()).collect()
                }
            };
            Answer::Reply(users_message(id, &users))
        }
        Asked::Open { channel, message } => match sync.store().channel(channel) {
            Some(opened) => Answer::Open {
                channel,
                community: opened.community,
                message,
            },
            None => Answer::Nothing,
        },
    }
}

/// `{aspen: 1, …}`, with `id` when the page gave one.
fn framed(id: Option<Value>, fields: Value) -> Value {
    let mut message = Map::new();
    message.insert("aspen".into(), json!(1));
    if let Some(id) = id {
        message.insert("id".into(), id);
    }
    if let Value::Object(fields) = fields {
        message.extend(fields);
    }
    Value::Object(message)
}

/// The answer to a `request`: the plugin's answer as it came, or status `0` when the deployment
/// could not be reached.
pub fn response_message(id: Option<Value>, answered: Result<PluginAnswer, Error>) -> Value {
    let (status, content_type, body) = match answered {
        Ok(answer) => (answer.status, answer.content_type, answer.body),
        Err(error) => {
            log::warn!("a plugin's route could not be called: {error:?}");
            (0, None, String::new())
        }
    };
    framed(
        id,
        json!({
            "type": "response", "status": status, "contentType": content_type, "body": body,
        }),
    )
}

/// The answer to a `users` question: those of `users` found, in the order asked.
pub fn users_message(id: Option<Value>, users: &[Option<User>]) -> Value {
    let named: Vec<Value> = users.iter().flatten().map(person).collect();
    framed(id, json!({ "type": "users", "users": named }))
}

/// What a view of `plugin` showing `channel` of `community` is told of `event`: its own
/// plugin's events for that channel, for the community, and for the person (published to
/// neither); `None` for every other.
pub fn event_message(
    event: &PluginEvent,
    plugin: &str,
    channel: ChannelId,
    community: Option<CommunityId>,
) -> Option<Value> {
    let ours = event.channel == Some(channel)
        || (event.channel.is_none() && (event.community.is_none() || event.community == community));
    (event.plugin == plugin && ours).then(|| {
        framed(
            None,
            json!({ "type": "event", "kind": event.kind, "payload": event.payload }),
        )
    })
}

/// What a view is told when the theme changes after `hello`, which carries the first.
pub fn theme_message(theme: &Theme) -> Value {
    framed(None, json!({ "type": "theme", "theme": theme }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANNEL: &str = "aaaaaaaa-aaaa-7aaa-8aaa-000000000001";
    const OTHER_CHANNEL: &str = "aaaaaaaa-aaaa-7aaa-8aaa-000000000002";
    const COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-000000000009";
    const OTHER_COMMUNITY: &str = "cccccccc-cccc-7ccc-8ccc-000000000008";
    const USER: &str = "11111111-1111-7111-8111-000000000002";

    fn id<T: serde::de::DeserializeOwned>(text: &str) -> T {
        serde_json::from_value(json!(text)).unwrap()
    }

    #[test]
    fn the_bridge_names_what_the_typescript_client_does() {
        let spec: Value =
            serde_json::from_str(include_str!("../../../../spec/plugin_view_bridge.json")).unwrap();
        assert_eq!(spec["themeTokens"], json!(THEME_TOKENS));
        assert_eq!(spec["maxUsersAsked"], json!(MAX_USERS_ASKED));
        assert_eq!(spec["viewFonts"], json!(VIEW_FONTS));
    }

    #[test]
    fn only_a_message_of_the_bridge_asks_anything() {
        for message in [
            json!({ "type": "open", "channel": CHANNEL }),
            json!({ "aspen": 2, "type": "open", "channel": CHANNEL }),
            json!({ "aspen": "1", "type": "open", "channel": CHANNEL }),
            json!({ "aspen": 1, "type": "close" }),
            json!({ "aspen": 1, "type": "request", "path": "x" }),
            json!({ "aspen": 1, "type": "request", "method": 1, "path": "x" }),
            json!({ "aspen": 1, "type": "users", "ids": [USER, 7] }),
            json!({ "aspen": 1, "type": "users", "ids": USER }),
            json!({ "aspen": 1, "type": "open", "channel": "general" }),
            json!([1]),
        ] {
            assert_eq!(Asked::read(&message), None, "{message}");
        }
    }

    #[test]
    fn a_request_is_read_with_what_it_names_and_its_id_kept_as_given() {
        let asked = Asked::read(&json!({
            "aspen": 1, "type": "request", "id": { "n": 3 }, "method": "POST",
            "path": "games/1", "query": "a=1", "body": "{}", "contentType": "text/plain",
        }));
        assert_eq!(
            asked,
            Some(Asked::Request {
                id: Some(json!({ "n": 3 })),
                call: PluginRouteCall {
                    method: "POST".into(),
                    path: "games/1".into(),
                    query: Some("a=1".into()),
                    body: Some("{}".into()),
                    // The page does not choose the type of what it sends: it is JSON.
                    content_type: None,
                },
            })
        );
        let bare = Asked::read(&json!({
            "aspen": 1, "type": "request", "method": "GET", "path": "x", "query": 5,
        }));
        let Some(Asked::Request { id, call }) = bare else {
            panic!("{bare:?}");
        };
        assert_eq!((id, call.query, call.body), (None, None, None));
    }

    #[test]
    fn at_most_a_hundred_people_are_asked_after() {
        let ids: Vec<String> = (0..150)
            .map(|n| format!("11111111-1111-7111-8111-{n:012}"))
            .collect();
        let mut asked = ids.clone();
        asked.insert(0, "not an id".into());
        let read = Asked::read(&json!({ "aspen": 1, "type": "users", "id": 1, "ids": asked }));
        let Some(Asked::Users {
            id: asked_as,
            ids: read,
        }) = read
        else {
            panic!("{read:?}");
        };
        assert_eq!(asked_as, Some(json!(1)));
        // The hundred are counted before one naming no one is dropped.
        assert_eq!(read.len(), MAX_USERS_ASKED - 1);
        assert_eq!(read[0], id::<UserId>(&ids[0]));
    }

    #[test]
    fn open_names_a_channel_and_perhaps_a_message() {
        assert_eq!(
            Asked::read(&json!({
                "aspen": 1, "type": "open", "channel": CHANNEL, "message": USER,
            })),
            Some(Asked::Open {
                channel: id(CHANNEL),
                message: Some(id(USER)),
            })
        );
        assert_eq!(
            Asked::read(&json!({ "aspen": 1, "type": "open", "channel": CHANNEL, "message": 4 })),
            Some(Asked::Open {
                channel: id(CHANNEL),
                message: None,
            })
        );
    }

    #[test]
    fn answers_carry_the_bridge_s_mark_and_the_page_s_id() {
        let answered = response_message(
            Some(json!("r1")),
            Ok(PluginAnswer {
                status: 201,
                content_type: Some("application/json".into()),
                body: "{}".into(),
            }),
        );
        assert_eq!(
            answered,
            json!({
                "aspen": 1, "type": "response", "id": "r1", "status": 201,
                "contentType": "application/json", "body": "{}",
            })
        );
        let unreached = response_message(
            None,
            Err(Error::Unreachable {
                server: "https://chat.example.org".into(),
                cause: "refused".into(),
            }),
        );
        assert_eq!(
            unreached,
            json!({ "aspen": 1, "type": "response", "status": 0, "contentType": null, "body": "" })
        );
        let user: User = crate::testing::record("user", json!({ "id": USER, "name": "ana" }));
        assert_eq!(
            users_message(Some(json!(2)), &[None, Some(user)]),
            json!({
                "aspen": 1, "type": "users", "id": 2,
                "users": [{ "id": USER, "name": "ana", "displayName": null }],
            })
        );
    }

    #[test]
    fn a_view_hears_its_plugin_s_events_for_its_channel_its_community_and_the_person() {
        let event = |plugin: &str, channel: Option<&str>, community: Option<&str>| PluginEvent {
            plugin: plugin.into(),
            kind: "moved".into(),
            channel: channel.map(id),
            community: community.map(id),
            payload: json!({ "to": "e4" }),
        };
        let heard = |event: &PluginEvent| {
            event_message(event, "chess", id(CHANNEL), Some(id(COMMUNITY))).is_some()
        };
        assert!(heard(&event("chess", Some(CHANNEL), Some(COMMUNITY))));
        assert!(heard(&event("chess", None, Some(COMMUNITY))));
        assert!(heard(&event("chess", None, None)));
        assert!(!heard(&event(
            "chess",
            Some(OTHER_CHANNEL),
            Some(COMMUNITY)
        )));
        assert!(!heard(&event("chess", None, Some(OTHER_COMMUNITY))));
        assert!(!heard(&event("draughts", Some(CHANNEL), None)));
        assert_eq!(
            event_message(
                &event("chess", None, None),
                "chess",
                id(CHANNEL),
                Some(id(COMMUNITY))
            ),
            Some(
                json!({ "aspen": 1, "type": "event", "kind": "moved", "payload": { "to": "e4" } })
            )
        );
    }

    #[test]
    fn a_theme_names_the_fonts_of_the_view_s_deployment() {
        let colors = THEME_TOKENS
            .into_iter()
            .map(|token| (token, css_color(1.0, 0.5, 0.0, 1.0)))
            .collect();
        let chosen = ChosenFonts {
            text: Some("AspenFont1".into()),
            code: None,
        };
        let fallbacks = FallbackFaces {
            scripts: vec!["Noto Sans Thai Variable".into(), "Noto Sans Yi".into()],
            han: vec![
                "Noto Sans JP Variable".into(),
                "Noto Sans SC Variable".into(),
            ],
        };
        let theme = Theme::new(
            colors,
            Scheme::Dark,
            &chosen,
            &fallbacks,
            "http://127.0.0.1:8000",
        );
        let told = theme_message(&theme);
        assert_eq!(told["type"], "theme");
        assert_eq!(told["theme"]["scheme"], "dark");
        assert_eq!(told["theme"]["colors"]["accent-soft"], "rgb(255, 128, 0)");
        assert_eq!(
            told["theme"]["fonts"]["stylesheet"],
            "http://127.0.0.1:8000/view-fonts.css"
        );
        assert_eq!(told["theme"]["fonts"]["faces"], json!([]));
        assert_eq!(
            told["theme"]["fonts"]["sans"],
            "\"AspenFont1\", \"Inclusive Sans Variable\", \"Noto Sans Variable\", \
             \"Aspen Noto Color Emoji\", \"Noto Sans Thai Variable\", \"Noto Sans Yi\", \
             \"Noto Sans JP Variable\", \"Noto Sans SC Variable\", ui-sans-serif, system-ui, \
             sans-serif"
        );
        assert_eq!(
            told["theme"]["fonts"]["mono"],
            "\"Intel One Mono Variable\", \"Aspen Noto Color Emoji\", ui-monospace, \
             SFMono-Regular, Menlo, Consolas, \"Noto Sans Variable\", \
             \"Noto Sans Thai Variable\", \"Noto Sans Yi\", \"Noto Sans JP Variable\", \
             \"Noto Sans SC Variable\", monospace"
        );
    }

    #[test]
    fn a_colour_is_written_as_css_computes_it() {
        assert_eq!(css_color(0.0, 0.0, 0.0, 1.0), "rgb(0, 0, 0)");
        assert_eq!(css_color(1.0, 1.0, 1.0, 0.5), "rgba(255, 255, 255, 0.5)");
        assert_eq!(css_color(1.0, 1.0, 1.0, 0.3), "rgba(255, 255, 255, 0.3)");
        assert_eq!(css_color(1.0, 1.0, 1.0, 0.254), "rgba(255, 255, 255, 0.25)");
        assert_eq!(css_color(1.0, 1.0, 1.0, 0.0), "rgba(255, 255, 255, 0)");
    }
}
