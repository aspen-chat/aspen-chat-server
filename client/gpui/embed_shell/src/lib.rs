//! The shell page that holds every page the GPUI client embeds (a provider's video player, a
//! plugin's view of a channel), and the small interface between that page and whatever hosts it.
//!
//! The shell is one page holding one iframe, which shows the embedded page with the attributes
//! [`frames`] reads from `spec/embed_frames.json`, the same the TypeScript client gives its own
//! iframes, so a page runs sandboxed alike everywhere. For a plugin's view the shell is also the
//! frame's side of the bridge of `spec/plugins.md` (Views), written in [`BRIDGE_SCRIPT`].
//!
//! Nothing here knows which browser shows the shell. A host (the desktop's CEF helper,
//! `aspen-browser`; a phone's system web view) does four things:
//!
//! 1. It loads [`page`] as the document at an address on [`SHELL_ORIGIN`]: the CEF helper
//!    answers the request for it, and a web view loads it as text with that origin as its base
//!    (`loadHTMLString(_:baseURL:)`, `loadDataWithBaseURL`). The page's main frame never goes
//!    anywhere else.
//! 2. It gives [`page`] a transport script defining `globalThis.aspenHost.send(text)`, through
//!    which the shell hands the host each message it has for the app, as JSON text that
//!    [`FromShell::read`] reads. The host takes these from the shell's main frame alone, never
//!    from the embedded page or a frame inside it: the CEF helper answers requests to the
//!    shell's origin only for the main frame, and a web view's message handler checks the frame
//!    a message came from.
//! 3. It runs [`ToShell::script`] in the shell's main frame for each message the app has for the
//!    page.
//! 4. It opens what the embedded page opens in a new window in the system's browser, and offers
//!    no downloads, file pickers, or permission prompts.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, OnceLock};

/// The host of the shell's origin. Twitch's player wants the embedding page's hostname as
/// `parent`, and in the GPUI client that page is the shell.
pub const SHELL_HOST: &str = "embed.aspen.invalid";

/// The origin of the shell page, `https` so that it is a secure context and sends a referrer as
/// the web client's pages do. Nothing is fetched from it: its page and any request to it are
/// answered by the host. `.invalid` can name no real host.
pub const SHELL_ORIGIN: &str = "https://embed.aspen.invalid";

/// The most bytes one message from the shell may hold; [`FromShell::read`] refuses a longer one.
pub const MAX_FROM_SHELL_BYTES: usize = 1 << 20;

/// The most bytes the files of a view's [`Face`]s may hold in all, so that they fit one message to
/// the browser helper once written as text.
pub const MAX_FACES_BYTES: usize = 40 << 20;

/// One of the person's own font faces drawn now, for a plugin's view, which can read none of the
/// app's files: the theme's `fonts.faces` of `spec/plugins.md`, which the shell gives the page with
/// `data` as the file's bytes.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Face {
    /// The alias the theme's stacks name its family by.
    pub family: String,
    /// As CSS writes `font-weight`: one weight, or a variable face's two bounds.
    pub weight: String,
    /// As CSS writes `font-style`.
    pub style: String,
    /// The font file, as base64 text.
    data: Arc<str>,
}

impl Face {
    pub fn new(family: String, weight: String, style: String, file: &[u8]) -> Face {
        Face {
            family,
            weight,
            style,
            data: base64::engine::general_purpose::STANDARD
                .encode(file)
                .into(),
        }
    }

    /// The font file itself.
    pub fn file(&self) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(&*self.data)
            .expect("`new` encoded it")
    }
}

/// What a view shows.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum Page {
    /// A provider's video player at `src`, framed as the video card frames it ([`frames`]'s
    /// `player`). `title` names the frame for assistive technology.
    Player { src: String, title: String },
    /// A plugin's view of a channel at `src`, framed as the plugin channel frames it ([`frames`]'s
    /// `pluginView`), with the bridge of `spec/plugins.md`.
    PluginView { src: String, title: String },
    /// A mail's `html` as the deployment wrote it (a newsletter's preview), framed as the
    /// TypeScript client frames it ([`frames`]'s `mail`): written into the frame with
    /// [`mail_document`], where it runs nothing and has an origin of its own.
    Mail { html: String, title: String },
}

/// The document a mail's `html` is shown in: `spec/embed_frames.json`'s `mailDocument`, which the
/// TypeScript client's preview writes too, with the mail's own markup in place of `{html}`.
pub fn mail_document(html: &str) -> String {
    frames().mail_document.replacen("{html}", html, 1)
}

/// The attributes of the iframe a page is put in, as `spec/embed_frames.json` gives them.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrameAttributes {
    pub sandbox: String,
    /// The permissions policy (`allow`); `None` gives the iframe no `allow` attribute.
    pub allow: Option<String>,
    pub referrer_policy: String,
}

impl FrameAttributes {
    /// Whether the page in the frame may make part of itself full screen: whether `allow` delegates
    /// `fullscreen` to it, without which the browser refuses the page's request.
    pub fn may_go_full_screen(&self) -> bool {
        self.allow.as_deref().is_some_and(|allow| {
            allow
                .split(';')
                .any(|feature| feature.split_whitespace().next() == Some("fullscreen"))
        })
    }
}

/// The frames of `spec/embed_frames.json`, which the TypeScript client's iframes have too.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Frames {
    pub player: FrameAttributes,
    pub plugin_view: FrameAttributes,
    pub mail: FrameAttributes,
    /// The document a mail is written into its frame as, with `{html}` where its markup goes.
    pub mail_document: String,
}

/// The frames both clients put pages in, read once from `spec/embed_frames.json`.
pub fn frames() -> &'static Frames {
    static FRAMES: OnceLock<Frames> = OnceLock::new();
    FRAMES.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../spec/embed_frames.json"))
            .expect("spec/embed_frames.json is the frames' attributes")
    })
}

impl Page {
    /// What the page is to assistive technology.
    pub fn title(&self) -> &str {
        match self {
            Page::Player { title, .. }
            | Page::PluginView { title, .. }
            | Page::Mail { title, .. } => title,
        }
    }

    /// The attributes of the iframe this page is put in.
    pub fn frame(&self) -> &'static FrameAttributes {
        match self {
            Page::Player { .. } => &frames().player,
            Page::PluginView { .. } => &frames().plugin_view,
            Page::Mail { .. } => &frames().mail,
        }
    }
}

/// The frame's side of a plugin view's bridge (`spec/plugins.md`, Views): it says `hello` to the
/// frame's first load with a `MessagePort`, passes on what the page posts over that port alone,
/// and closes the port at any later load. The shell runs it, and the web build's page for its own
/// iframes.
pub const BRIDGE_SCRIPT: &str = include_str!("bridge.js");

/// The shell's own script, which makes the iframe from the page's config and joins a plugin
/// view's bridge to the host's transport.
const SHELL_SCRIPT: &str = include_str!("shell.js");

/// A message the shell hands its host for the app, read from the text the shell passed to
/// `aspenHost.send`.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromShell {
    /// What a plugin's view posted over its port, as it posted it.
    Bridge { message: serde_json::Value },
    /// A plugin's view loaded a page after its first: the view has left, and its port is closed.
    Left,
}

impl FromShell {
    /// The message `text` holds, or `None` when it is longer than [`MAX_FROM_SHELL_BYTES`] or is
    /// no message this build knows; a shell newer than the app may send one it does not.
    pub fn read(text: &str) -> Option<FromShell> {
        if text.len() > MAX_FROM_SHELL_BYTES {
            return None;
        }
        serde_json::from_str(text).ok()
    }
}

/// A message the app has for the shell, which the host hands over by running
/// [`ToShell::script`] in the shell's main frame.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToShell {
    /// For a plugin's view: posts `message` to the page over its port, if it still holds one.
    /// The app gives each message its `"aspen": 1`.
    Post { message: serde_json::Value },
    /// For a plugin's view: what the next `hello` says, from now on.
    Context { context: serde_json::Value },
    /// For a plugin's view: the person's own faces drawn now, which every theme posted and every
    /// `hello` names from now on.
    Faces { faces: Vec<Face> },
    /// The view was entered by keyboard (Tab or Shift-Tab): the frame takes the focus, and the
    /// page's own order of focus goes on from there.
    Enter,
}

impl ToShell {
    /// The script that hands this message to the shell. JSON is a JavaScript expression, so the
    /// message is written as it is.
    pub fn script(&self) -> String {
        let message = serde_json::to_string(self).expect("a message to the shell is JSON");
        format!("aspenShell.receive({message})")
    }
}

/// What the shell's script reads to make its iframe.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Config<'a> {
    kind: &'static str,
    src: &'a str,
    /// The frame's document, written into it (`srcdoc`) in place of loading `src`.
    srcdoc: Option<String>,
    title: &'a str,
    sandbox: &'a str,
    allow: Option<&'a str>,
    referrer_policy: &'a str,
    context: Option<&'a serde_json::Value>,
    faces: &'a [Face],
}

/// The shell page showing `page`, whose first `hello` (for a plugin's view) says `context`, its
/// theme naming `faces`, until a [`ToShell::Context`] or a [`ToShell::Faces`] replaces either, and which reaches its host through `transport`, the host's
/// script defining `globalThis.aspenHost` (see the crate's documentation).
///
/// The page holds every script it runs, so it needs nothing fetched; its Content-Security-Policy
/// allows those scripts by hash and nothing else. `transport` is the host's own constant, and
/// must not hold `</script`, which would end it early.
pub fn page(
    page: &Page,
    context: Option<&serde_json::Value>,
    faces: &[Face],
    transport: &str,
) -> String {
    assert!(
        !transport.to_ascii_lowercase().contains("</script"),
        "a transport script cannot be put in the page whole"
    );
    let frame = page.frame();
    let (kind, src, srcdoc, title) = match page {
        Page::Player { src, title } => ("player", src.as_str(), None, title),
        Page::PluginView { src, title } => ("pluginView", src.as_str(), None, title),
        Page::Mail { html, title } => ("mail", "", Some(mail_document(html)), title),
    };
    let (context, faces) = match page {
        Page::PluginView { .. } => (context, faces),
        Page::Player { .. } | Page::Mail { .. } => (None, &[][..]),
    };
    // A written frame keeps the policy of the page that wrote it, as the TypeScript client's does
    // the web client's: a mail's pictures load from wherever it names them.
    let images = match page {
        Page::Mail { .. } => " img-src https: http: data:;",
        Page::Player { .. } | Page::PluginView { .. } => "",
    };
    let config = Config {
        kind,
        src,
        srcdoc,
        title,
        sandbox: &frame.sandbox,
        allow: frame.allow.as_deref(),
        referrer_policy: &frame.referrer_policy,
        context,
        faces,
    };
    // A script element ends at the first `</script>`, which no `<` written as an escape can
    // begin; JSON has `<` only inside its strings, where the escape means the same.
    let config = serde_json::to_string(&config)
        .expect("the frame's config is JSON")
        .replace('<', "\\u003c");
    let scripts = [transport, BRIDGE_SCRIPT, SHELL_SCRIPT];
    let hashes: String = scripts
        .iter()
        .map(|script| {
            let digest = Sha256::digest(script.as_bytes());
            let hash = base64::engine::general_purpose::STANDARD.encode(digest);
            format!(" 'sha256-{hash}'")
        })
        .collect();
    let scripts: String = scripts
        .iter()
        .map(|script| format!("<script>{script}</script>"))
        .collect();
    // `connect-src 'self'` lets a transport post to the shell's origin, as the CEF helper's does.
    format!(
        "<!doctype html>\
         <html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         script-src{hashes}; style-src 'unsafe-inline'; connect-src 'self';{images} \
         frame-src https: http: data:\">\
         <style>html,body{{margin:0;width:100%;height:100%;overflow:hidden;background:transparent}}\
         iframe{{display:block;border:0;width:100%;height:100%}}</style>\
         <script type=\"application/json\" id=\"aspen-frame\">{config}</script>\
         {scripts}</head><body></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TRANSPORT: &str = "globalThis.aspenHost = { send() {} };";

    /// The text of the first element of `html` opened by `open`, up to its `</script>`.
    fn script_after<'a>(html: &'a str, open: &str) -> &'a str {
        let start = html.find(open).unwrap() + open.len();
        &html[start..start + html[start..].find("</script>").unwrap()]
    }

    #[test]
    fn the_shell_s_own_scripts_can_be_put_in_the_page_whole() {
        for script in [BRIDGE_SCRIPT, SHELL_SCRIPT] {
            assert!(!script.to_ascii_lowercase().contains("</script"));
        }
    }

    #[test]
    fn a_plugin_view_shares_no_origin_and_sends_no_referrer() {
        let frames = frames();
        assert!(frames.player.sandbox.contains("allow-same-origin"));
        assert!(!frames.plugin_view.sandbox.contains("allow-same-origin"));
        assert_eq!(frames.plugin_view.allow, None);
        assert_eq!(frames.plugin_view.referrer_policy, "no-referrer");
    }

    #[test]
    fn only_a_player_may_go_full_screen() {
        let frames = frames();
        assert!(frames.player.may_go_full_screen());
        assert!(!frames.plugin_view.may_go_full_screen());
        assert!(!frames.mail.may_go_full_screen());
    }

    #[test]
    fn an_embedded_page_cannot_close_the_config_early() {
        let page = Page::Player {
            src: "https://example.com/?a=</script><script>alert(1)</script>".into(),
            title: "</script>".into(),
        };
        let html = super::page(&page, None, &[], TRANSPORT);
        assert_eq!(html.matches("</script>").count(), 4, "{html}");
        let config: serde_json::Value =
            serde_json::from_str(script_after(&html, r#"id="aspen-frame">"#)).unwrap();
        assert_eq!(
            config["src"],
            "https://example.com/?a=</script><script>alert(1)</script>"
        );
        assert_eq!(config["kind"], "player");
        assert_eq!(config["sandbox"], page.frame().sandbox.as_str());
        assert_eq!(config["context"], serde_json::Value::Null);
    }

    #[test]
    fn only_a_plugin_view_is_given_context_and_faces() {
        let context = json!({ "channel": "</script>", "theme": { "bg": "#000" } });
        let plugin_view = Page::PluginView {
            src: "https://chat.example/view".into(),
            title: "Board".into(),
        };
        let faces = [Face::new(
            "AspenFont1".into(),
            "100 900".into(),
            "normal".into(),
            b"file",
        )];
        let html = page(&plugin_view, Some(&context), &faces, TRANSPORT);
        let config: serde_json::Value =
            serde_json::from_str(script_after(&html, r#"id="aspen-frame">"#)).unwrap();
        assert_eq!(config["context"], context);
        assert_eq!(config["kind"], "pluginView");
        assert_eq!(
            config["faces"],
            json!([{
                "family": "AspenFont1",
                "weight": "100 900",
                "style": "normal",
                "data": "ZmlsZQ==",
            }])
        );

        let player = Page::Player {
            src: "https://example.com/".into(),
            title: "Video".into(),
        };
        let html = page(&player, Some(&context), &faces, TRANSPORT);
        let config: serde_json::Value =
            serde_json::from_str(script_after(&html, r#"id="aspen-frame">"#)).unwrap();
        assert_eq!(config["context"], serde_json::Value::Null);
        assert_eq!(config["faces"], json!([]));
    }

    #[test]
    fn a_mail_is_written_into_a_frame_that_runs_nothing() {
        let mail = Page::Mail {
            html: "<p>News</p><script>alert(1)</script>".into(),
            title: "Preview".into(),
        };
        assert_eq!(mail.frame().sandbox, "");
        let html = page(&mail, Some(&json!({ "channel": "c" })), &[], TRANSPORT);
        let config: serde_json::Value =
            serde_json::from_str(script_after(&html, r#"id="aspen-frame">"#)).unwrap();
        assert_eq!(config["kind"], "mail");
        assert_eq!(config["src"], "");
        assert_eq!(config["context"], serde_json::Value::Null);
        let written = config["srcdoc"].as_str().unwrap();
        assert!(written.starts_with("<!doctype html>"), "{written}");
        assert!(
            written.contains("<body style=\"font-family:system-ui"),
            "{written}"
        );
        assert!(
            written.ends_with("<p>News</p><script>alert(1)</script></body>"),
            "{written}"
        );
        assert!(html.contains("img-src https: http: data:;"));
        let player = page(
            &Page::Player {
                src: "https://example.com/".into(),
                title: "Video".into(),
            },
            None,
            &[],
            TRANSPORT,
        );
        assert!(!player.contains("img-src"));
    }

    #[test]
    fn the_policy_allows_each_script_the_page_holds_and_no_other() {
        let page = super::page(
            &Page::Player {
                src: "https://example.com/".into(),
                title: "Video".into(),
            },
            None,
            &[],
            TRANSPORT,
        );
        let policy = script_after(&page, "Content-Security-Policy\" content=\"");
        let policy = &policy[..policy.find('"').unwrap()];
        let allowed: Vec<&str> = policy
            .split(';')
            .find_map(|directive| directive.trim().strip_prefix("script-src "))
            .unwrap()
            .split(' ')
            .collect();
        let held: Vec<String> = page
            .split("<script>")
            .skip(1)
            .map(|rest| {
                let script = &rest[..rest.find("</script>").unwrap()];
                let digest = Sha256::digest(script.as_bytes());
                format!(
                    "'sha256-{}'",
                    base64::engine::general_purpose::STANDARD.encode(digest)
                )
            })
            .collect();
        assert_eq!(held.len(), 3);
        assert_eq!(allowed, held);
        assert!(page.find("<script>").unwrap() > page.find("Content-Security-Policy").unwrap());
    }

    #[test]
    fn the_shell_s_messages_are_read_whole() {
        assert_eq!(
            FromShell::read(r#"{"type":"bridge","message":{"aspen":1,"type":"request"}}"#),
            Some(FromShell::Bridge {
                message: json!({ "aspen": 1, "type": "request" })
            })
        );
        assert_eq!(FromShell::read(r#"{"type":"left"}"#), Some(FromShell::Left));
        assert_eq!(FromShell::read(r#"{"type":"bridge"}"#), None);
        assert_eq!(FromShell::read(r#"{"type":"later"}"#), None);
        assert_eq!(FromShell::read("not json"), None);
        let long = format!(
            r#"{{"type":"bridge","message":"{}"}}"#,
            "a".repeat(MAX_FROM_SHELL_BYTES)
        );
        assert_eq!(FromShell::read(&long), None);
    }

    #[test]
    fn messages_to_the_shell_are_one_call() {
        assert_eq!(
            ToShell::Post {
                message: json!({ "aspen": 1, "text": "</script>\u{2028}" })
            }
            .script(),
            "aspenShell.receive({\"type\":\"post\",\"message\":{\"aspen\":1,\"text\":\"</script>\u{2028}\"}})"
        );
        assert_eq!(
            ToShell::Context {
                context: json!(null)
            }
            .script(),
            r#"aspenShell.receive({"type":"context","context":null})"#
        );
        assert_eq!(
            ToShell::Enter.script(),
            r#"aspenShell.receive({"type":"enter"})"#
        );
    }
}
