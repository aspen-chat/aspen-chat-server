//! What plugins add to the app: their settings' form, the glyph of each kind of channel they
//! add, the dashboard's and a community's lists of them, and what they put in conversations.

pub mod drawn;
pub mod settings_form;

use crate::icons::Icon;
use aspen_client_core::plugins::PluginMark;

/// The icon of a plugin's kind of channel (`PluginGlyph`).
pub fn glyph(mark: PluginMark) -> Icon {
    match mark {
        PluginMark::Board => Icon::Notebook,
        PluginMark::Calendar => Icon::CalendarBlank,
        PluginMark::List => Icon::ListBullets,
        PluginMark::Chat => Icon::ChatsCircle,
        PluginMark::Game => Icon::GameController,
        PluginMark::Unknown => Icon::PuzzlePiece,
    }
}

#[cfg(test)]
mod tests {
    use super::drawn::{Pressing, card};
    use super::settings_form::SettingsForm;
    use crate::theme::{self, Choices};
    use aspen_client_api::PluginInfo;
    use aspen_client_core::i18n::tr;
    use aspen_client_core::net::{
        Client, ClientOptions, MemoryDeviceCredentialStore, MemorySessionStore, MemoryStorage,
        UnrecordedSession,
    };
    use aspen_client_core::plugins::settings::text_draft;
    use aspen_client_core::store::RecordStore;
    use aspen_client_core::sync::Sync;
    use aspen_client_io::Io;
    use aspen_wire::message_enum::Message;
    use aspen_wire::plugin::settings::SettingField;
    use futures::FutureExt as _;
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Context, IntoElement, ParentElement as _, Render,
        TestAppContext, Window, WindowAppearance, div,
    };
    use serde_json::{Map, Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// `kind`'s record in `spec/store_templates.json`, with `fields` in place of its own.
    fn record<T: serde::de::DeserializeOwned>(kind: &str, fields: Value) -> T {
        let templates: Value =
            serde_json::from_str(include_str!("../../../../../spec/store_templates.json")).unwrap();
        let mut record = templates[kind].clone();
        for (name, value) in fields.as_object().unwrap() {
            record[name] = value.clone();
        }
        serde_json::from_value(record).unwrap()
    }

    fn plugin() -> PluginInfo {
        record(
            "plugin",
            json!({ "messages": {
                "title": "The match", "score": "Score", "chart": "By quarter",
                "greeting": "Greeting", "tint": "Tint",
            } }),
        )
    }

    /// What the app installs before its first window.
    fn installed(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::apply(Choices::default(), WindowAppearance::Light, cx);
        });
    }

    /// Whether `window` shows `text` to assistive technology, drawn afresh.
    fn shows(window: AnyWindowHandle, text: &str, cx: &mut TestAppContext) -> bool {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find_by_label(text).is_some()
        })
        .unwrap()
    }

    struct Carded {
        store: RecordStore,
        message: Message,
        io: Io,
    }

    impl Render for Carded {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let pressing = Pressing {
                button: None,
                failure: None,
                on_press: None,
            };
            div().children(card(
                &self.message,
                &self.store,
                None,
                &self.io,
                pressing,
                cx,
            ))
        }
    }

    #[gpui_kit::test]
    fn a_card_shows_the_rest_of_itself_beside_a_value_this_build_does_not_know(
        cx: &mut TestAppContext,
    ) {
        installed(cx);
        let plugin = plugin();
        let text = |key: &str| json!({ "key": key, "args": {} });
        let message = record(
            "message",
            json!({ "card": {
                "plugin": plugin.id, "title": text("title"), "buttons": [],
                "fields": [
                    { "label": text("chart"), "value": { "type": "chart", "bars": [3, 4] } },
                    { "label": text("score"), "value": { "type": "count", "count": 7 } },
                ],
            } }),
        );
        let mut store = RecordStore::new(Rc::new(|| 0));
        store.set_plugins(vec![plugin]);
        let window = cx.add_window(|_, _| Carded {
            store,
            message,
            io: Io::new().unwrap(),
        });
        for said in [
            "By quarter".into(),
            tr::plugins::unknown_card_value(),
            "Score".into(),
            "7".into(),
        ] {
            assert!(shows(window.into(), &said, cx), "the card lacks {said}");
        }
    }

    #[gpui_kit::test]
    fn a_setting_this_build_does_not_know_is_named_and_left_as_it_is(cx: &mut TestAppContext) {
        installed(cx);
        let fields: Vec<SettingField> = serde_json::from_value(json!([
            { "name": "greeting", "label": "greeting", "type": "text" },
            { "name": "tint", "label": "tint", "type": "colour", "required": true },
        ]))
        .unwrap();
        let Value::Object(values) = json!({ "greeting": "hello", "tint": { "hue": 120 } }) else {
            unreachable!()
        };
        let io = Io::new().unwrap();
        let client = Client::new(ClientOptions {
            base_url: "https://aspen.example".into(),
            loopback_plain_text: false,
            transport: Rc::new(io.clone()),
            runtime: Rc::new(io.clone()),
            sessions: Box::new(MemorySessionStore::default()),
            unrecorded_session: UnrecordedSession::Adopt,
            devices: Box::new(MemoryDeviceCredentialStore::default()),
            clock: None,
            solver: io.solver(),
        })
        .unwrap();
        let sync = Sync::new(
            client,
            Rc::new(io.clone()),
            Rc::new(io),
            Rc::new(|_| {}),
            Rc::new(MemoryStorage::default()),
        )
        .unwrap();
        let sent: Rc<RefCell<Vec<Map<String, Value>>>> = Rc::default();
        let saved = Rc::clone(&sent);
        let window = cx.add_window(|window, cx| {
            SettingsForm::new(
                sync,
                "settings",
                plugin(),
                fields,
                values,
                Vec::new(),
                None,
                Rc::new(move |patch| {
                    saved.borrow_mut().push(patch);
                    async { Ok(()) }.boxed_local()
                }),
                window,
                cx,
            )
        });
        assert!(shows(window.into(), "Tint", cx), "the setting is not named");
        assert!(shows(window.into(), &tr::plugins::unknown_setting(), cx));
        window
            .update(cx, |form, window, cx| {
                // With nothing edited there is nothing to save, whatever the unknown one holds.
                form.save(window, cx);
                form.set("greeting", text_draft("hi"), cx);
                form.save(window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        let Value::Object(patch) = json!({ "greeting": "hi" }) else {
            unreachable!()
        };
        assert_eq!(*sent.borrow(), [patch]);
    }
}
