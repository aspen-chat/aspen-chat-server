//! System notifications over the XDG notifications D-Bus interface, via
//! `notify-rust`.

use gpui_util::collections::FxHashMap;
use std::cell::RefCell;
use std::rc::Rc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    ForegroundExecutor, SharedString, SystemNotification, SystemNotificationResponse, Task,
};

/// The XDG action key invoked when the user activates the notification body
/// rather than a specific action button.
const DEFAULT_ACTION: &str = "default";

type ResponseCallback = Rc<RefCell<Option<Box<dyn FnMut(SystemNotificationResponse)>>>>;

pub(crate) struct SystemNotificationState {
    response_sender: mpsc::UnboundedSender<SystemNotificationResponse>,
    response_receiver: Option<mpsc::UnboundedReceiver<SystemNotificationResponse>>,
    callback: ResponseCallback,
    _response_task: Option<Task<()>>,
}

impl SystemNotificationState {
    pub(crate) fn new() -> Self {
        let (response_sender, response_receiver) = mpsc::unbounded();
        Self {
            response_sender,
            response_receiver: Some(response_receiver),
            callback: Rc::new(RefCell::new(None)),
            _response_task: None,
        }
    }

    pub(crate) fn show(&self, app_name: Option<&str>, notification: SystemNotification) {
        let mut builder = notify_rust::Notification::new();
        if let Some(app_name) = app_name {
            builder.appname(app_name);
        }
        builder
            .summary(&notification.title)
            .body(&notification.body)
            .action(DEFAULT_ACTION, DEFAULT_ACTION);
        let mut action_ids = FxHashMap::default();
        for (index, action) in notification.actions.iter().enumerate() {
            let transport_id = format!("gpui-action-{index}");
            builder.action(&transport_id, &action.label);
            action_ids.insert(transport_id, action.id.clone());
        }
        let built = builder.finalize();

        let sender = self.response_sender.clone();
        let tag = notification.tag.clone();
        // `show` connects to the session bus and `wait_for_action` blocks
        // until the notification closes, so both run off the UI thread.
        let spawn_result = std::thread::Builder::new()
            .name("system-notification".to_string())
            .spawn(move || match built.show() {
                Ok(handle) => handle.wait_for_action(|action| {
                    let action_id = match action {
                        // Sent by `notify-rust` when the notification closes
                        // without being activated.
                        "__closed" => return,
                        transport_id => {
                            let Some(action_id) = response_action_id(transport_id, &action_ids)
                            else {
                                log::warn!(
                                    "system notification returned unknown action {transport_id:?}"
                                );
                                return;
                            };
                            action_id
                        }
                    };
                    sender
                        .unbounded_send(SystemNotificationResponse { tag, action_id })
                        .ok();
                }),
                Err(error) => log::warn!("failed to show system notification: {error}"),
            });
        if let Err(error) = spawn_result {
            log::warn!("failed to spawn system notification thread: {error}");
        }
    }

    pub(crate) fn dismiss(&self, _tag: &str) {
        // The XDG notifications protocol only allows closing via the
        // server-assigned id on a live handle, which `wait_for_action`
        // consumes; stale notifications simply age out of the shade.
    }

    pub(crate) fn on_response(
        &mut self,
        executor: &ForegroundExecutor,
        callback: Box<dyn FnMut(SystemNotificationResponse)>,
    ) {
        *self.callback.borrow_mut() = Some(callback);

        // Responses arrive from per-notification threads; this task hands
        // them to the registered callback on the main thread.
        if let Some(mut receiver) = self.response_receiver.take() {
            let callback = self.callback.clone();
            self._response_task = Some(executor.spawn(async move {
                while let Some(response) = receiver.next().await {
                    // Take the callback out for the call: it may re-enter the
                    // platform or replace itself.
                    let taken = callback.borrow_mut().take();
                    if let Some(mut taken) = taken {
                        taken(response);
                        callback.borrow_mut().get_or_insert(taken);
                    }
                }
            }));
        }
    }
}

fn response_action_id(
    transport_id: &str,
    action_ids: &FxHashMap<String, SharedString>,
) -> Option<Option<SharedString>> {
    if transport_id == DEFAULT_ACTION {
        Some(None)
    } else {
        action_ids.get(transport_id).cloned().map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_action_ids_do_not_collide_with_transport_action_ids() {
        let action_ids = FxHashMap::from_iter([
            ("gpui-action-0".to_string(), SharedString::from("default")),
            ("gpui-action-1".to_string(), SharedString::from("__closed")),
        ]);

        assert_eq!(response_action_id(DEFAULT_ACTION, &action_ids), Some(None));
        assert_eq!(
            response_action_id("gpui-action-0", &action_ids),
            Some(Some("default".into()))
        );
        assert_eq!(
            response_action_id("gpui-action-1", &action_ids),
            Some(Some("__closed".into()))
        );
        assert_eq!(response_action_id("unknown", &action_ids), None);
    }
}

/// Aspen fork: a notification shown, and its body clicked, through a notification service on a
/// session bus of the test's own.
#[cfg(test)]
mod delivery_tests {
    use std::collections::HashMap;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use ashpd::zbus;
    use futures::StreamExt as _;
    use futures::channel::mpsc as async_mpsc;
    use gpui::{SystemNotification, SystemNotificationResponse, WindowingModes};

    use crate::linux::platform::display_mode_tests::{SCENARIO_ENV, run_scenario_in};
    use crate::linux::power::tests::TestBus;

    const APP_NAME: &str = "Aspen notification test";
    const TAG: &str = "account/domain/channel/message";
    const TITLE: &str = "Mira in #general";
    const BODY: &str = "Did the build pass?";
    const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
    const INTERFACE: &str = "org.freedesktop.Notifications";
    const NOTIFICATION_ID: u32 = 7;

    /// What the service was asked to show.
    #[derive(Debug, PartialEq)]
    struct Shown {
        app_name: String,
        summary: String,
        body: String,
        actions: Vec<String>,
    }

    /// A notification service that records each notification and shows nothing.
    struct Service(mpsc::Sender<Shown>);

    #[zbus::interface(name = "org.freedesktop.Notifications", crate = "ashpd::zbus")]
    impl Service {
        #[expect(clippy::too_many_arguments, reason = "the interface's Notify method")]
        fn notify(
            &self,
            app_name: String,
            _replaces_id: u32,
            _app_icon: String,
            summary: String,
            body: String,
            actions: Vec<String>,
            _hints: HashMap<String, zbus::zvariant::OwnedValue>,
            _expire_timeout: i32,
        ) -> u32 {
            self.0
                .send(Shown {
                    app_name,
                    summary,
                    body,
                    actions,
                })
                .ok();
            NOTIFICATION_ID
        }

        fn get_capabilities(&self) -> Vec<String> {
            vec!["actions".to_owned(), "body".to_owned()]
        }

        fn get_server_information(&self) -> (String, String, String, String) {
            (
                "recorder".to_owned(),
                "aspen".to_owned(),
                "0".to_owned(),
                "1.2".to_owned(),
            )
        }

        fn close_notification(&self, _id: u32) {}
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the service answers on threads of its own, timed by the wall clock"
    )]
    fn a_shown_notification_reaches_the_service_and_its_click_comes_back() {
        const NAME: &str = "a_shown_notification_reaches_the_service_and_its_click_comes_back";
        // The parent runs the bus and the service; the child, `delivered_and_clicked`, shows the
        // notification on that bus, which its environment names.
        if std::env::var_os(SCENARIO_ENV).is_some() {
            run_scenario_in(
                module_path!(),
                NAME,
                WindowingModes::HEADLESS,
                &[],
                delivered_and_clicked,
            );
            return;
        }
        let (_bus, address) = TestBus::start().expect("start a private D-Bus daemon");
        let (shown_sender, shown) = mpsc::channel();
        let service = smol::block_on(async {
            zbus::connection::Builder::address(address.as_str())?
                .name(INTERFACE)?
                .serve_at(OBJECT_PATH, Service(shown_sender))?
                .build()
                .await
        })
        .expect("serve the notification service");
        let service = Arc::new(service);
        let (clicked_sender, clicked) = mpsc::channel::<()>();
        // The child subscribes to ActionInvoked only once Notify has answered, so the click is
        // sent again until the child has gone.
        let clicker = std::thread::spawn({
            let service = service.clone();
            move || {
                let first = shown.recv_timeout(Duration::from_secs(30));
                if first.is_ok() {
                    while let Err(mpsc::RecvTimeoutError::Timeout) =
                        clicked.recv_timeout(Duration::from_millis(100))
                    {
                        smol::block_on(service.emit_signal(
                            None::<()>,
                            OBJECT_PATH,
                            INTERFACE,
                            "ActionInvoked",
                            &(NOTIFICATION_ID, "default"),
                        ))
                        .ok();
                    }
                }
                first
            }
        });

        run_scenario_in(
            module_path!(),
            NAME,
            WindowingModes::HEADLESS,
            &[("DBUS_SESSION_BUS_ADDRESS", address.as_str())],
            delivered_and_clicked,
        );
        drop(clicked_sender);

        let shown = clicker
            .join()
            .expect("the clicker thread")
            .expect("the service was asked to show a notification");
        assert_eq!(
            shown,
            Shown {
                app_name: APP_NAME.to_owned(),
                summary: TITLE.to_owned(),
                body: BODY.to_owned(),
                actions: vec![
                    super::DEFAULT_ACTION.to_owned(),
                    super::DEFAULT_ACTION.to_owned()
                ],
            }
        );
    }

    fn delivered_and_clicked(cx: &mut gpui::AsyncApp) -> futures::future::LocalBoxFuture<'_, ()> {
        Box::pin(async move {
            let (responses, mut responded) = async_mpsc::unbounded();
            cx.update(|cx| {
                cx.set_app_identity("com.aspen_chat.NotificationTest", APP_NAME);
                cx.on_system_notification_response(move |response, _| {
                    responses.unbounded_send(response).ok();
                });
                cx.show_system_notification(SystemNotification {
                    tag: TAG.into(),
                    title: TITLE.into(),
                    body: BODY.into(),
                    actions: Vec::new(),
                });
            });
            let timeout = cx.background_executor().timer(Duration::from_secs(30));
            let response = futures::future::select(responded.next(), timeout).await;
            let futures::future::Either::Left((Some(response), _)) = response else {
                panic!("no response to the notification's click");
            };
            assert_eq!(
                response,
                SystemNotificationResponse {
                    tag: TAG.into(),
                    action_id: None,
                }
            );
        })
    }
}
