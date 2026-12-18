//! The shared vectors in `spec/markup/`, `spec/spoiler_vectors.json`,
//! `spec/reply_preview_vectors.json`, and `spec/emoji_completion_vectors.json`'s `queryAt`,
//! which the TypeScript client runs too (`markupVectors.test.ts`, `maskSpoilers.test.ts`,
//! `replyPreview.test.ts`, `emojiCompletionVectors.test.ts`), so the two read every message
//! alike; `spec/markup/pasted_invites.json`, which `inviteCode.test.ts` runs, so the two read a
//! pasted invite alike; and `spec/markup/share_links.json`, which `links.test.ts` runs, so the
//! two share the same links. Each file's `description` says what its cases hold.

use aspen_client_markup::links::{
    SelfLinkTarget, SelfRoute, channel_url, community_url, message_url, pasted_invite,
};
use aspen_client_markup::prose::prose;
use aspen_client_markup::reply_preview::{REPLY_PREVIEW_MAX_CHARS, reply_preview};
use aspen_client_markup::syntax::{Align, Kind, MentionKind, Node};
use aspen_client_markup::{
    KnownHosts, LinkTarget, link_target, markdown_tree, mask_spoilers, spoilered_links,
};
use serde_json::{Value, json};

fn spec(name: &str) -> Value {
    let path = format!("{}/../../../spec/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn vectors(file: &Value) -> &Vec<Value> {
    file["vectors"].as_array().expect("a list of vectors")
}

fn string(value: &Value) -> &str {
    value.as_str().expect("a string")
}

/// `node` as the vectors write it (`trees.json`'s `description`).
fn normalized(node: &Node) -> Value {
    let mut out = match &node.kind {
        Kind::Root => json!({"type": "root"}),
        Kind::Paragraph => json!({"type": "paragraph"}),
        Kind::Heading { depth } => json!({"type": "heading", "depth": depth}),
        Kind::ThematicBreak => json!({"type": "thematicBreak"}),
        Kind::Blockquote => json!({"type": "blockquote"}),
        Kind::List {
            ordered,
            start,
            spread,
        } => json!({"type": "list", "ordered": ordered, "start": start, "spread": spread}),
        Kind::ListItem { checked, spread } => {
            json!({"type": "listItem", "checked": checked, "spread": spread})
        }
        Kind::Code { lang, meta, value } => {
            json!({"type": "code", "lang": lang, "meta": meta, "value": value})
        }
        Kind::Html { value } => json!({"type": "html", "value": value}),
        Kind::Table { align } => {
            let align: Vec<Value> = align
                .iter()
                .map(|align| match align {
                    Align::Left => json!("left"),
                    Align::Center => json!("center"),
                    Align::Right => json!("right"),
                    Align::None => Value::Null,
                })
                .collect();
            json!({"type": "table", "align": align})
        }
        Kind::TableRow => json!({"type": "tableRow"}),
        Kind::TableCell => json!({"type": "tableCell"}),
        Kind::FootnoteDefinition { identifier, label } => {
            json!({"type": "footnoteDefinition", "identifier": identifier, "label": label})
        }
        Kind::FootnoteReference { identifier, label } => {
            json!({"type": "footnoteReference", "identifier": identifier, "label": label})
        }
        Kind::Text(text) => json!({"type": "text", "value": text.value}),
        Kind::Emphasis => json!({"type": "emphasis"}),
        Kind::Strong => json!({"type": "strong"}),
        Kind::Delete => json!({"type": "delete"}),
        Kind::InlineCode { value } => json!({"type": "inlineCode", "value": value}),
        Kind::Break => json!({"type": "break"}),
        Kind::Link { url, title } => json!({"type": "link", "url": url, "title": title}),
        Kind::Named(named) => panic!("{named:?} left as it was written"),
        Kind::Spoiler => json!({"type": "spoiler"}),
        Kind::Mention { kind, id } => {
            let kind = match kind {
                MentionKind::User => "user",
                MentionKind::Role => "role",
                MentionKind::Everyone => "everyone",
            };
            json!({"type": "mention", "kind": kind, "id": id})
        }
        Kind::CustomEmoji { id } => json!({"type": "customEmoji", "id": id}),
        Kind::AfterText => json!({"type": "afterText"}),
        Kind::AfterTextRow => json!({"type": "afterTextRow"}),
    };
    let holds_children = match &node.kind {
        Kind::ThematicBreak
        | Kind::Code { .. }
        | Kind::Html { .. }
        | Kind::FootnoteReference { .. }
        | Kind::Text(_)
        | Kind::InlineCode { .. }
        | Kind::Break
        | Kind::AfterText => false,
        Kind::Root
        | Kind::Paragraph
        | Kind::Heading { .. }
        | Kind::Blockquote
        | Kind::List { .. }
        | Kind::ListItem { .. }
        | Kind::Table { .. }
        | Kind::TableRow
        | Kind::TableCell
        | Kind::FootnoteDefinition { .. }
        | Kind::Emphasis
        | Kind::Strong
        | Kind::Delete
        | Kind::Link { .. }
        | Kind::Named(_)
        | Kind::Spoiler
        | Kind::Mention { .. }
        | Kind::CustomEmoji { .. }
        | Kind::AfterTextRow => true,
    };
    if holds_children {
        out["children"] = node.children.iter().map(normalized).collect();
    }
    out
}

/// Every case's failure, so one run shows them all.
fn report(failures: Vec<String>, total: usize) {
    assert!(
        failures.is_empty(),
        "{} of {total} cases failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

#[test]
fn trees_are_drawn_as_the_vectors_say() {
    let file = spec("markup/trees.json");
    let cases = vectors(&file);
    let mut failures = Vec::new();
    for case in cases {
        let content = string(&case["content"]);
        let tree: Value = markdown_tree(content)
            .children
            .iter()
            .map(normalized)
            .collect();
        if tree != case["tree"] {
            failures.push(format!(
                "{}: {content:?}\n  expected {}\n  got      {}",
                string(&case["name"]),
                case["tree"],
                tree
            ));
        }
    }
    report(failures, cases.len());
}

/// The text of each link in `node`, and the text outside them, in order.
fn links_and_words(node: &Node, links: &mut Vec<String>, words: &mut Vec<String>) {
    match (&node.kind, node.as_text()) {
        (Kind::Link { .. }, _) => {
            let mut text = Vec::new();
            for child in &node.children {
                links_and_words(child, &mut Vec::new(), &mut text);
            }
            links.push(text.concat());
        }
        (_, Some(text)) => words.push(text.value.clone()),
        _ => {
            for child in &node.children {
                links_and_words(child, links, words);
            }
        }
    }
}

/// A draft's spelling is checked in its prose, which is told from the text before bare addresses
/// and the parts of named links are found, so this holds the two readings together.
#[test]
fn no_address_a_vector_draws_is_prose() {
    let file = spec("markup/trees.json");
    let mut checked = 0;
    for case in vectors(&file) {
        let content = string(&case["content"]);
        let (mut links, mut words) = (Vec::new(), Vec::new());
        links_and_words(&markdown_tree(content), &mut links, &mut words);
        for link in links {
            // Text like the link's may be written elsewhere as words.
            if words.iter().any(|text| text.contains(&link)) {
                continue;
            }
            checked += 1;
            for range in prose(content) {
                assert!(
                    !content[range].contains(&link),
                    "{}: {link:?} is prose in {content:?}",
                    string(&case["name"])
                );
            }
        }
    }
    assert!(checked > 100, "only {checked} addresses were looked for");
}

/// What a link target is, as `link_targets.json` writes it.
fn target_json(target: &LinkTarget) -> Value {
    match target {
        LinkTarget::SelfLink(SelfLinkTarget { domain, route }) => {
            let place = |place: &aspen_client_markup::links::Place| json!({"community": place.community, "channel": place.channel});
            let route = match route {
                SelfRoute::Deployment => json!({"kind": "deployment"}),
                SelfRoute::Community { community } => {
                    json!({"kind": "community", "community": community})
                }
                SelfRoute::Channel { place: at } => {
                    let mut route = place(at);
                    route["kind"] = json!("channel");
                    route
                }
                SelfRoute::Message { place: at, message } => {
                    let mut route = place(at);
                    route["kind"] = json!("message");
                    route["message"] = json!(message);
                    route
                }
                SelfRoute::Thread { place: at, thread } => {
                    let mut route = place(at);
                    route["kind"] = json!("thread");
                    route["thread"] = json!(thread);
                    route
                }
                SelfRoute::Dms => json!({"kind": "dms"}),
                SelfRoute::Invite { code } => json!({"kind": "invite", "code": code}),
                SelfRoute::Registration { code } => {
                    json!({"kind": "registration", "code": code})
                }
                SelfRoute::Admin { tab } => json!({"kind": "admin", "tab": tab}),
                SelfRoute::BotAdd { bot, permissions } => {
                    json!({"kind": "botAdd", "bot": bot, "permissions": permissions})
                }
                SelfRoute::Attributions => json!({"kind": "attributions"}),
            };
            json!({"selfLink": {"domain": domain, "route": route}})
        }
        LinkTarget::Invite { code, domain } => json!({"invite": {"code": code, "domain": domain}}),
        LinkTarget::External(url) => json!({"external": url}),
        LinkTarget::Text => json!("text"),
    }
}

#[test]
fn links_lead_where_the_vectors_say() {
    let file = spec("markup/link_targets.json");
    let hosts_of = |key: &str| -> Vec<String> {
        file["hosts"][key]
            .as_array()
            .expect("a list of hosts")
            .iter()
            .map(|host| string(host).to_owned())
            .collect()
    };
    let hosts = KnownHosts {
        home: hosts_of("home"),
        foreign: hosts_of("foreign"),
    };
    let cases = vectors(&file);
    let mut failures = Vec::new();
    for case in cases {
        let href = string(&case["href"]);
        let target = target_json(&link_target(href, &hosts));
        if target != case["target"] {
            failures.push(format!(
                "{}: {href:?}\n  expected {}\n  got      {target}",
                string(&case["name"]),
                case["target"]
            ));
        }
    }
    report(failures, cases.len());
}

#[test]
fn shared_links_are_made_as_the_vectors_say() {
    let file = spec("markup/share_links.json");
    let cases = vectors(&file);
    assert!(!cases.is_empty());
    for case in cases {
        let name = string(&case["name"]);
        let base = string(&case["base"]);
        let community = case["community"].as_str();
        let made = match (case["channel"].as_str(), case["message"].as_str()) {
            (Some(channel), Some(message)) => message_url(base, community, channel, message),
            (Some(channel), None) => channel_url(base, community, channel),
            (None, None) => community_url(base, community.expect("a community's id")),
            (None, Some(_)) => panic!("{name}: a message names its channel"),
        };
        assert_eq!(made.as_deref(), Some(string(&case["url"])), "{name}");
    }
}

#[test]
fn pasted_invites_are_read_as_the_vectors_say() {
    let file = spec("markup/pasted_invites.json");
    let hosts = |hosts: &Value| -> Vec<String> {
        hosts
            .as_array()
            .expect("a list of hosts")
            .iter()
            .map(|host| string(host).to_owned())
            .collect()
    };
    let home = hosts(&file["hosts"]["home"]);
    let cases = vectors(&file);
    let mut failures = Vec::new();
    for case in cases {
        let input = string(&case["input"]);
        let own = case.get("home").map(hosts);
        let read = pasted_invite(input, own.as_deref().unwrap_or(&home))
            .map(|(code, domain)| json!({"code": code, "domain": domain}))
            .unwrap_or(Value::Null);
        if read != case["invite"] {
            failures.push(format!(
                "{}: {input:?}\n  expected {}\n  got      {read}",
                string(&case["name"]),
                case["invite"]
            ));
        }
    }
    report(failures, cases.len());
}

/// What stands for a spoiler in a spoiler vector's `shown`, and for code in `shown` and `hidden`.
const SPOILER: &str = "▮";
const CODE: &str = "⌷";

/// What a spoiler vector says of `content`: what is shown of it, and what each spoiler hides
/// (`maskSpoilers.test.ts`'s `read`).
fn read_spoilers(content: &str) -> (String, Vec<String>) {
    let Some(tree) = aspen_client_markup::spoiler_tree(content) else {
        return (spaced(content), Vec::new());
    };
    let mut shown = String::new();
    let mut hidden: Vec<String> = Vec::new();
    walk(&tree, &tree, false, &mut shown, &mut hidden);
    (
        spaced(&shown),
        hidden.iter().map(|text| spaced(text)).collect(),
    )
}

fn walk(node: &Node, root: &Node, spoiled: bool, shown: &mut String, hidden: &mut Vec<String>) {
    let add = |text: &str, shown: &mut String, hidden: &mut Vec<String>| {
        if spoiled {
            hidden.last_mut().expect("a spoiler open").push_str(text);
        } else {
            shown.push_str(text);
        }
    };
    let is_spoiler = matches!(node.kind, Kind::Spoiler);
    if is_spoiler && !spoiled {
        shown.push_str(SPOILER);
        hidden.push(String::new());
    }
    match &node.kind {
        Kind::Text(text) => add(&text.value, shown, hidden),
        Kind::InlineCode { .. } | Kind::Code { .. } => add(CODE, shown, hidden),
        // The nodes that hold nothing: a break, a rule, HTML, a footnote's reference.
        Kind::ThematicBreak | Kind::Html { .. } | Kind::FootnoteReference { .. } | Kind::Break => {
            add(" ", shown, hidden)
        }
        _ => {
            for child in &node.children {
                walk(child, root, spoiled || is_spoiler, shown, hidden);
            }
            let inline = matches!(
                node.kind,
                Kind::Emphasis | Kind::Strong | Kind::Delete | Kind::Link { .. } | Kind::Spoiler
            );
            if !inline && !std::ptr::eq(node, root) {
                shown.push('\n');
            }
        }
    }
}

fn spaced(text: &str) -> String {
    text.split([' ', '\t', '\n', '\r', '\u{0C}'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn spoilers_are_where_the_spoiler_vectors_say() {
    let file = spec("spoiler_vectors.json");
    let cases = vectors(&file);
    let mut failures = Vec::new();
    for case in cases {
        let content = string(&case["content"]);
        let expected_hidden: Vec<String> = case["hidden"]
            .as_array()
            .expect("a list of hidden texts")
            .iter()
            .map(|text| string(text).to_owned())
            .collect();
        let (shown, hidden) = read_spoilers(content);
        if shown != string(&case["shown"]) || hidden != expected_hidden {
            failures.push(format!(
                "{}: {content:?}\n  expected {:?} {expected_hidden:?}\n  got      {shown:?} {hidden:?}",
                string(&case["name"]),
                string(&case["shown"]),
            ));
        }
        // `maskSpoilers` writes one word for each spoiler.
        let words = mask_spoilers(content, SPOILER).matches(SPOILER).count();
        if words != expected_hidden.len() {
            failures.push(format!(
                "{}: {content:?} masks {words} spoilers, not {}",
                string(&case["name"]),
                expected_hidden.len()
            ));
        }
    }
    report(failures, cases.len());
}

#[test]
fn spoilers_hide_what_the_vectors_say() {
    let file = spec("markup/spoilers.json");
    let cases = vectors(&file);
    let mut failures = Vec::new();
    for case in cases {
        let content = string(&case["content"]);
        let got = json!({
            "masked": mask_spoilers(content, "[spoiler]"),
            "links": spoilered_links(content).into_iter().collect::<Vec<_>>(),
        });
        let expected = json!({"masked": case["masked"], "links": case["links"]});
        if got != expected {
            failures.push(format!(
                "{}: {content:?}\n  expected {expected}\n  got      {got}",
                string(&case["name"]),
            ));
        }
    }
    report(failures, cases.len());
}

#[test]
fn reply_lines_are_what_the_vectors_say() {
    let file = spec("reply_preview_vectors.json");
    assert_eq!(file["maxChars"], REPLY_PREVIEW_MAX_CHARS);
    let cases = vectors(&file);
    let mut failures = Vec::new();
    for case in cases {
        let content = string(&case["content"]);
        let got = reply_preview(content, string(&case["spoiler"]), str::to_owned);
        let expected = string(&case["preview"]);
        if got != expected {
            failures.push(format!(
                "{}: {content:?}\n  expected {expected:?}\n  got      {got:?}",
                string(&case["name"]),
            ));
        }
    }
    report(failures, cases.len());
}

#[test]
fn colon_words_are_where_the_emoji_vectors_say() {
    let file = spec("emoji_completion_vectors.json");
    for case in file["queryAt"].as_array().expect("queryAt") {
        let (before, after) = (string(&case["before"]), string(&case["after"]));
        let text = format!("{before}{after}");
        let found = aspen_client_markup::custom_emoji::query_at(&text, before.len())
            .map(|query| json!({"lead": &text[..query.start], "query": query.query}));
        assert_eq!(
            found.unwrap_or(Value::Null),
            case["found"],
            "{}",
            case["name"]
        );
    }
}
