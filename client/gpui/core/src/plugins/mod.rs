//! Drawing what plugins say and declare, with no code of any plugin's: a plugin's text from its
//! catalogue (`packages/protocol/src/plugins.ts`), the mark of a channel of its kind
//! (`PluginGlyph`), and its settings as a form keeps them ([`settings`]).
//! `spec/plugin_text_vectors.json` holds the text to the TypeScript client's.

pub mod settings;

use crate::store::RecordStore;
use aspen_client_api::{Glyph, PluginInfo};
use aspen_wire::plugin::PluginText;
use std::collections::BTreeMap;

/// `text` in the reader's language, from `plugin`'s catalogue (`messages`, which the deployment
/// writes in that language) with its `%{name}` placeholders filled from its `args`; the key itself
/// when the catalogue lacks it, which a plugin's checks at install rule out for every key its
/// manifest names. A placeholder with no value stays as written. The TypeScript client's
/// `pluginText`.
pub fn plugin_text(plugin: &PluginInfo, text: &PluginText) -> String {
    let template = plugin.messages.get(&text.key).unwrap_or(&text.key);
    fill(template, &text.args)
}

/// A key of `plugin`'s catalogue with nothing filled in, as a setting's label is (`pluginKey`).
pub fn plugin_key(plugin: &PluginInfo, key: &str) -> String {
    fill(
        plugin.messages.get(key).map_or(key, String::as_str),
        &BTreeMap::new(),
    )
}

/// `template` with each `%{name}` (a name of at least one character, holding no `}`) replaced by
/// `args`' value for it, in one pass: what is filled in is never read for placeholders.
fn fill(template: &str, args: &BTreeMap<String, String>) -> String {
    let mut filled = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("%{") {
        filled.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}').filter(|end| *end > 0) {
            Some(end) => {
                let name = &after[..end];
                match args.get(name) {
                    Some(value) => filled.push_str(value),
                    None => filled.push_str(&rest[start..start + 2 + end + 1]),
                }
                rest = &after[end + 1..];
            }
            // `%{}` names nothing, and an unclosed `%{` is text: both are kept, and reading goes
            // on after the `%`, as a pattern that finds no placeholder there would.
            None => {
                filled.push('%');
                rest = &rest[start + 1..];
            }
        }
    }
    filled.push_str(rest);
    filled
}

/// Which mark a channel of a plugin's kind takes, by the glyph its kind declares; `None` for a
/// kind no plugin the deployment runs declares, or a glyph this build does not know, both drawn
/// as a puzzle piece (`PluginGlyph`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginMark {
    Board,
    Calendar,
    List,
    Chat,
    Game,
    Unknown,
}

impl PluginMark {
    pub fn of(glyph: Option<Glyph>) -> PluginMark {
        match glyph {
            Some(Glyph::Board) => PluginMark::Board,
            Some(Glyph::Calendar) => PluginMark::Calendar,
            Some(Glyph::List) => PluginMark::List,
            Some(Glyph::Chat) => PluginMark::Chat,
            Some(Glyph::Game) => PluginMark::Game,
            Some(Glyph::Unrecognized) | None => PluginMark::Unknown,
        }
    }
}

/// The mark of a channel of the plugin kind `plugin_type` (`Channel.plugin_type`): its kind's
/// glyph, or the puzzle piece when no plugin the deployment runs adds it.
pub fn channel_mark(store: &RecordStore, plugin_type: Option<&str>) -> PluginMark {
    PluginMark::of(
        plugin_type
            .and_then(|plugin_type| store.plugin_kind(plugin_type))
            .map(|(_, kind)| kind.glyph),
    )
}

/// The names of `plugins`, joined as the reader's language joins a short list
/// (`plugins.listJoin`), for "(changed by …)" and the DM notice.
pub fn names(plugins: &[&str]) -> String {
    plugins.join(&crate::i18n::tr::plugins::list_join())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Vectors {
        messages: BTreeMap<String, String>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        name: String,
        key: String,
        args: BTreeMap<String, String>,
        text: String,
    }

    fn plugin(messages: BTreeMap<String, String>) -> PluginInfo {
        serde_json::from_value(serde_json::json!({
            "id": "org.example.filter",
            "version": "1.0.0",
            "name": "Filter",
            "description": "Filters",
            "author": null,
            "homepage": null,
            "mode": "optIn",
            "dms": false,
            "principal": null,
            "principalPermissions": [],
            "communitySettings": [],
            "channelTypes": [],
            "messages": messages,
        }))
        .unwrap()
    }

    #[test]
    fn text_passes_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../../../../spec/plugin_text_vectors.json"))
                .unwrap();
        let plugin = plugin(vectors.messages);
        for case in vectors.cases {
            let text = PluginText {
                key: case.key,
                args: case.args,
            };
            assert_eq!(plugin_text(&plugin, &text), case.text, "{}", case.name);
        }
        assert_eq!(plugin_key(&plugin, "watched"), "Mentions %{word}");
        assert_eq!(plugin_key(&plugin, "missing"), "missing");
    }

    #[test]
    fn a_glyph_this_build_does_not_know_is_a_puzzle_piece() {
        assert_eq!(PluginMark::of(Some(Glyph::Board)), PluginMark::Board);
        assert_eq!(
            PluginMark::of(Some(Glyph::Unrecognized)),
            PluginMark::Unknown
        );
        assert_eq!(PluginMark::of(None), PluginMark::Unknown);
    }
}
