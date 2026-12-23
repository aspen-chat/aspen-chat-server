//! Signing one device in from another by a sign-in code (`OtherDeviceSignIn`, `DeviceLinkCode`,
//! `TypeDeviceLinkCode`, `DeviceLinkScreen`). A computer shows a code with its user code beside
//! it, and never scans one: signed out, to be signed in by a phone; signed in, to sign a phone
//! in. Either may type the user code another device shows instead, and a sign-in code opened as
//! a link (`aspen://app/device-link`) is taken as a typed one is.

use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::fonts::{CodeFont, Tracking as _};
use crate::icons::Icon;
use crate::layout::BesideLarge as _;
use crate::manage::{failed, field_label, hint, labelled};
use crate::security::reauth::with_reauth;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{
    DeviceLink, DeviceLinkAccount, DeviceLinkKind, DeviceLinkProgress, DeviceLinkStatus,
    ProblemCode,
};
#[cfg(not(target_family = "wasm"))]
use aspen_client_core::device_link::this_system;
use aspen_client_core::device_link::{
    POLL_INTERVAL, device_link_path, device_name, normalize_user_code,
};
use aspen_client_core::i18n::{self, tr};
use aspen_client_core::identity::name_shown;
use aspen_client_core::invite_links::share_base;
use aspen_client_core::net::{Client, DeviceLinkClaimed, DeviceLinkTaken, Error, host_of};
use aspen_client_core::qr::QrDrawing;
use aspen_client_io::Io;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// How large the code is drawn: easy for a phone to read from arm's length.
const CODE_SIZE: f32 = 224.;

/// What this device calls itself to the one that confirms a code: the app natively, the browser
/// on the web, and the system it runs on.
pub fn this_device_name() -> String {
    #[cfg(not(target_family = "wasm"))]
    return device_name(&tr::app_name(), this_system());
    #[cfg(target_family = "wasm")]
    {
        let agent = aspen_client_io::user_agent();
        let app = aspen_client_core::device_link::browser_of(&agent)
            .map_or_else(tr::app_name, str::to_owned);
        device_name(&app, aspen_client_core::device_link::system_of(&agent))
    }
}

/// The ways into another device: showing a code, and typing one another device shows.
pub fn other_device_buttons(client: &Client, io: &Io) -> Div {
    let signed_in = client.session().is_some();
    let label = if signed_in {
        tr::device_link::offer()
    } else {
        tr::device_link::request()
    };
    // Beside the sign-in form's own button these are as large as it.
    let sized = |button: Button| if signed_in { button } else { button.large() };
    let (shown, typed) = ((client.clone(), io.clone()), (client.clone(), io.clone()));
    h_flex()
        .gap_2()
        .flex_wrap()
        .child(
            sized(Button::new("device-link-show"))
                .outline()
                .icon(Icon::DeviceMobile.sized(18.))
                .label(label.clone())
                .on_click(move |_, window, cx| {
                    open_code(&shown.0, &shown.1, label.clone(), window, cx)
                }),
        )
        .child(
            sized(Button::new("device-link-type"))
                .outline()
                .icon(Icon::Keyboard.sized(18.))
                .label(tr::device_link::type_instead())
                .on_click(move |_, window, cx| open_typing(&typed.0, &typed.1, window, cx)),
        )
}

/// Shows a new sign-in code in a dialog headed `heading`.
pub fn open_code(client: &Client, io: &Io, heading: String, window: &mut Window, cx: &mut App) {
    let code = cx.new(|cx| CodeShown::new(client.clone(), io.clone(), window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .w(px(400.))
            .title(heading.clone())
            .child(code.clone())
    });
}

/// Asks for the user code another device shows, in a dialog that goes on as that code's screen.
pub fn open_typing(client: &Client, io: &Io, window: &mut Window, cx: &mut App) {
    let typing = cx.new(|cx| Typing::new(client.clone(), io.clone(), window, cx));
    dialogs::open(window, cx, Enter::InFields, move |dialog, _, _| {
        dialog
            .w(px(400.))
            .title(tr::device_link::type_heading())
            .child(typing.clone())
    });
}

/// A sign-in code this signed-in device was handed as a link, as a screen of its own in place
/// of the channel (`DeviceLinkRoute`, signed in): its heading over the code's [`Taking`], which
/// tells [`Left`] once its person leaves it.
pub struct LinkPage {
    taking: Entity<Taking>,
    _left: Subscription,
}

impl EventEmitter<Left> for LinkPage {}

impl LinkPage {
    pub fn new(
        client: Client,
        io: Io,
        server: String,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let taking = cx.new(|cx| Taking::new(client, io, server, id, None, false, window, cx));
        let left = cx.subscribe(&taking, |_, _, _: &Left, cx| cx.emit(Left));
        LinkPage {
            taking,
            _left: left,
        }
    }
}

impl Render for LinkPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("device-link-page")
            .flex_1()
            .items_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(rems(24.))
                    .gap_4()
                    .child(crate::sign_in::title(
                        "device-link-heading",
                        tr::device_link::screen_heading(),
                    ))
                    .child(self.taking.clone()),
            )
    }
}

enum Shown {
    Starting,
    Showing {
        link: DeviceLink,
        verifier: Option<String>,
        drawing: Option<Rc<QrDrawing>>,
    },
    Scanned {
        link: DeviceLink,
        verifier: Option<String>,
        device_name: String,
    },
    /// A signed-in device typed the code, so this device's person confirms its account first.
    ConfirmAccount {
        link: DeviceLink,
        verifier: String,
        account: DeviceLinkAccount,
    },
    Accepted {
        link: DeviceLink,
        verifier: String,
        account: DeviceLinkAccount,
    },
    Approved {
        device_name: String,
    },
    /// Past its time, with the code it showed, which is drawn covered.
    Expired(Option<Rc<QrDrawing>>),
    Failed(String),
}

/// A sign-in code shown for another device (`DeviceLinkCode`). It lasts five minutes, counted
/// on the deployment's clock; then it blurs and offers a new one. A code still live when the
/// dialog closes is cancelled.
pub struct CodeShown {
    client: Client,
    io: Io,
    shown: Shown,
    /// The links shared are made under, once the deployment's profile is read.
    share: Option<String>,
    polling: Option<Task<()>>,
    _ticking: Option<Task<()>>,
    _release: Subscription,
}

impl CodeShown {
    fn new(client: Client, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let release = cx.on_release(|shown: &mut CodeShown, cx| {
            if let Some(id) = shown.live() {
                let client = shown.client.clone();
                cx.spawn(async move |_| {
                    let _ = client.cancel_device_link(&id).await;
                })
                .detach();
            }
        });
        let mut shown = CodeShown {
            client,
            io,
            shown: Shown::Starting,
            share: None,
            polling: None,
            _ticking: None,
            _release: release,
        };
        shown.make(window, cx);
        shown
    }

    /// The code still waiting to be used, which closing cancels.
    fn live(&self) -> Option<String> {
        match &self.shown {
            Shown::Showing { link, .. }
            | Shown::Scanned { link, .. }
            | Shown::ConfirmAccount { link, .. }
            | Shown::Accepted { link, .. } => Some(link.id.clone()),
            Shown::Starting | Shown::Approved { .. } | Shown::Expired(_) | Shown::Failed(_) => None,
        }
    }

    /// The code drawn while it shows.
    fn drawing(&self) -> Option<Rc<QrDrawing>> {
        match &self.shown {
            Shown::Showing { drawing, .. } => drawing.clone(),
            Shown::Starting
            | Shown::Scanned { .. }
            | Shown::ConfirmAccount { .. }
            | Shown::Accepted { .. }
            | Shown::Approved { .. }
            | Shown::Expired(_)
            | Shown::Failed(_) => None,
        }
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = Shown::Starting;
        self.polling = None;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |shown, cx| {
            let share = client
                .deployment_profile()
                .await
                .ok()
                .map(|profile| share_base(Some(profile.web_client_url), None));
            let name = this_device_name();
            let made = with_reauth(&client, &io, || client.start_device_link(&name), cx).await;
            let _ = shown.update_in(cx, |shown, _, cx| {
                shown.share = share;
                match made {
                    Ok(Some((link, verifier))) => shown.show(link, verifier, cx),
                    Ok(None) => shown.shown = Shown::Failed(tr::device_link::not_verified()),
                    Err(error) => {
                        shown.shown = Shown::Failed(failure_text(&error, shown.client.base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show(&mut self, link: DeviceLink, verifier: Option<String>, cx: &mut Context<Self>) {
        let base = self.share.clone().unwrap_or_else(|| share_base(None, None));
        let text = base + &device_link_path(self.client.base_url(), &link.id);
        let drawing = QrDrawing::new(&text).ok().map(Rc::new);
        self.shown = Shown::Showing {
            link,
            verifier,
            drawing,
        };
        self.poll(cx);
        // The countdown is redrawn each second, and the code expires on the deployment's clock.
        self._ticking = Some(cx.spawn(async move |shown, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let ticking = shown.update(cx, |shown, cx| {
                    let Shown::Showing { link, drawing, .. } = &shown.shown else {
                        return false;
                    };
                    if link.expires_at.timestamp_millis() <= shown.client.server_now_ms() {
                        shown.shown = Shown::Expired(drawing.clone());
                    }
                    cx.notify();
                    true
                });
                if !matches!(ticking, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Asks how the code stands, each read waiting for it to move on from what was last heard:
    /// claiming it, when this device asked to be signed in, or whether it was scanned, when it
    /// offers its account. The reads are [`paced`].
    fn poll(&mut self, cx: &mut Context<Self>) {
        self.polling = Some(cx.spawn(async move |shown, cx| {
            let executor = cx.background_executor().clone();
            paced(&executor, async || {
                let Ok(Some(asking)) = shown.update(cx, |shown, _| shown.asking()) else {
                    return false;
                };
                let answer = asking.ask().await;
                let going = shown.update(cx, |shown, cx| {
                    let going = shown.heard(answer);
                    cx.notify();
                    going
                });
                matches!(going, Ok(true))
            })
            .await;
        }));
    }

    /// What to ask now, while the code waits, and the status shown, which the read waits for
    /// the code to leave.
    fn asking(&self) -> Option<Asking> {
        let client = self.client.clone();
        match &self.shown {
            Shown::Showing { link, verifier, .. } | Shown::Scanned { link, verifier, .. } => {
                let heard = Some(match &self.shown {
                    Shown::Scanned { .. } => DeviceLinkStatus::Scanned,
                    _ => DeviceLinkStatus::Waiting,
                });
                Some(match verifier {
                    Some(verifier) => Asking::Claim {
                        client,
                        id: link.id.clone(),
                        verifier: verifier.clone(),
                        account: None,
                        heard,
                    },
                    None => Asking::Progress {
                        client,
                        id: link.id.clone(),
                        heard,
                    },
                })
            }
            Shown::Accepted {
                link,
                verifier,
                account,
            } => Some(Asking::Claim {
                client,
                id: link.id.clone(),
                verifier: verifier.clone(),
                account: Some(account.user_id),
                // Approved already, so naming the account signs this device in at once.
                heard: None,
            }),
            Shown::ConfirmAccount { .. } => Some(Asking::Nothing),
            Shown::Starting | Shown::Approved { .. } | Shown::Expired(_) | Shown::Failed(_) => None,
        }
    }

    /// Moves on by what the deployment said; `false` once there is nothing more to ask.
    fn heard(&mut self, answer: Answer) -> bool {
        match answer {
            Answer::Nothing => true,
            Answer::Claimed(Ok(DeviceLinkClaimed::SignedIn)) => {
                // The session is stored, and the root shows the app in this screen's place.
                self.shown = Shown::Approved {
                    device_name: String::new(),
                };
                false
            }
            Answer::Claimed(Ok(DeviceLinkClaimed::Scanned { device_name })) => {
                if let Shown::Showing { link, verifier, .. }
                | Shown::Scanned { link, verifier, .. } = &self.shown
                {
                    self.shown = Shown::Scanned {
                        link: link.clone(),
                        verifier: verifier.clone(),
                        device_name,
                    };
                }
                true
            }
            Answer::Claimed(Ok(DeviceLinkClaimed::ConfirmAccount(account))) => {
                if let Shown::Showing {
                    link,
                    verifier: Some(verifier),
                    ..
                }
                | Shown::Scanned {
                    link,
                    verifier: Some(verifier),
                    ..
                } = &self.shown
                {
                    self.shown = Shown::ConfirmAccount {
                        link: link.clone(),
                        verifier: verifier.clone(),
                        account,
                    };
                }
                true
            }
            Answer::Claimed(Ok(DeviceLinkClaimed::Waiting)) => true,
            Answer::Progress(Ok(DeviceLinkProgress::Scanned(scanned))) => {
                if let Shown::Showing { link, .. } = &self.shown {
                    self.shown = Shown::Scanned {
                        link: link.clone(),
                        verifier: None,
                        device_name: scanned.device_name,
                    };
                }
                true
            }
            // A step this build has no screen for leaves the code shown as it is, asked after
            // until it is scanned or expires.
            Answer::Progress(Ok(
                DeviceLinkProgress::Waiting
                | DeviceLinkProgress::Approved
                | DeviceLinkProgress::Unrecognized,
            )) => true,
            Answer::Claimed(Err(error)) | Answer::Progress(Err(error)) => {
                self.shown = if error.is(ProblemCode::DeviceLinkExpired) {
                    Shown::Expired(self.drawing())
                } else {
                    Shown::Failed(failure_text(&error, self.client.base_url()))
                };
                false
            }
        }
    }

    fn decline(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.live() {
            let client = self.client.clone();
            cx.spawn(async move |_, _| {
                let _ = client.cancel_device_link(&id).await;
            })
            .detach();
        }
        self.shown = Shown::Expired(self.drawing());
        self.polling = None;
        cx.notify();
    }

    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Shown::Scanned {
            link, device_name, ..
        } = &self.shown
        else {
            return;
        };
        let (client, id, device_name) = (self.client.clone(), link.id.clone(), device_name.clone());
        self.polling = None;
        cx.spawn_in(window, async move |shown, cx| {
            let approved = client.approve_device_link(&id).await;
            let _ = shown.update(cx, |shown, cx| {
                shown.shown = match approved {
                    Ok(()) => {
                        crate::announce::announce(
                            tr::device_link::approved_offer(&device_name),
                            cx,
                        );
                        Shown::Approved { device_name }
                    }
                    Err(error) => Shown::Failed(failure_text(&error, shown.client.base_url())),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn accept_account(&mut self, cx: &mut Context<Self>) {
        if let Shown::ConfirmAccount {
            link,
            verifier,
            account,
        } = &self.shown
        {
            self.shown = Shown::Accepted {
                link: link.clone(),
                verifier: verifier.clone(),
                account: account.clone(),
            };
            self.poll(cx);
            cx.notify();
        }
    }

    fn new_code_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("device-link-new-code")
            .primary()
            .large()
            .icon(Icon::ArrowClockwise.sized(16.))
            .label(tr::device_link::new_code())
            .on_click(cx.listener(|shown, _, window, cx| shown.make(window, cx)))
    }
}

/// Runs `step` until it answers false, each run beginning at least `POLL_INTERVAL` after the one
/// before it began, so a deployment that answers a read at once, as one that predates waiting
/// does, is asked no faster. A run's answer takes effect as it ends; only the next run waits.
async fn paced(executor: &BackgroundExecutor, mut step: impl AsyncFnMut() -> bool) {
    loop {
        let next = executor.timer(POLL_INTERVAL);
        if !step().await {
            break;
        }
        next.await;
    }
}

/// A question about a waiting code, and the status last heard, which the read waits for the
/// code to leave.
enum Asking {
    Nothing,
    Claim {
        client: Client,
        id: String,
        verifier: String,
        account: Option<aspen_wire::UserId>,
        heard: Option<DeviceLinkStatus>,
    },
    Progress {
        client: Client,
        id: String,
        heard: Option<DeviceLinkStatus>,
    },
}

enum Answer {
    Nothing,
    Claimed(Result<DeviceLinkClaimed, Error>),
    Progress(Result<DeviceLinkProgress, Error>),
}

impl Asking {
    async fn ask(self) -> Answer {
        match self {
            Asking::Nothing => Answer::Nothing,
            Asking::Claim {
                client,
                id,
                verifier,
                account,
                heard,
            } => Answer::Claimed(
                client
                    .claim_device_link(&id, &verifier, account, heard)
                    .await,
            ),
            Asking::Progress { client, id, heard } => {
                Answer::Progress(client.device_link_progress(&id, heard).await)
            }
        }
    }
}

/// A warning drawn so it is read: the code is a secret, or a stranger's code is a trap.
pub(crate) fn caution(id: &'static str, text: String, cx: &App) -> impl IntoElement + use<> {
    let tokens = cx.tokens();
    h_flex()
        .id(id)
        .role(Role::Note)
        .aria_label(text.clone())
        .gap_2()
        .items_start()
        .rounded_md()
        .border_1()
        .border_color(tokens.away)
        .px_3()
        .py_2()
        .text_sm()
        .child(Icon::Warning.sized(18.).text_color(tokens.away).flex_none())
        .child(div().flex_1().min_w_0().child(text))
        .test_support()
}

/// The account a device would be signed in to, as its picture and its names.
fn account_card(account: &DeviceLinkAccount, cx: &App) -> Div {
    let tokens = cx.tokens();
    let name = name_shown(account.display_name.as_deref(), &account.user_name).to_owned();
    // The handle beneath only where the name above is not the handle's own.
    let named = name != account.user_name;
    h_flex()
        .gap_3()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(tokens.line)
        .px_3()
        .py_2()
        .child(crate::avatar::avatar_at(
            &name,
            account.icon.as_ref().map(|icon| icon.download_url.as_str()),
            crate::avatar::AvatarSize::Lg,
            cx,
        ))
        .child(
            v_flex()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name))
                .when(named, |this| {
                    this.child(
                        div()
                            .text_sm()
                            .text_color(tokens.ink_muted)
                            .truncate()
                            .child(format!("@{}", account.user_name)),
                    )
                }),
        )
}

fn alert(id: &'static str, text: String, cx: &App) -> AnyElement {
    failed(id, Some(text), cx).expect("a failure was given")
}

impl Render for CodeShown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let offering = self.client.session().is_some();
        let tokens = cx.tokens();
        let body = match &self.shown {
            Shown::Scanned { device_name, .. } if offering => v_flex()
                .gap_3()
                .child(
                    crate::spoken::said(
                        "device-link-scanned",
                        tr::device_link::confirm_offer(device_name),
                    )
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .test_support(),
                )
                .child(caution(
                    "device-link-offer-warning",
                    tr::device_link::confirm_offer_warning(),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("device-link-decline")
                                .outline()
                                .beside_large()
                                .label(tr::device_link::decline())
                                .on_click(cx.listener(|shown, _, _, cx| shown.decline(cx))),
                        )
                        .child(
                            Button::new("device-link-approve")
                                .primary()
                                .large()
                                .label(tr::device_link::approve())
                                .on_click(
                                    cx.listener(|shown, _, window, cx| shown.approve(window, cx)),
                                ),
                        ),
                )
                .into_any_element(),
            Shown::ConfirmAccount { account, .. } => v_flex()
                .gap_3()
                .child(field_label(tr::device_link::confirm_account()))
                .child(account_card(account, cx))
                .child(caution(
                    "device-link-account-warning",
                    tr::device_link::confirm_account_warning(),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("device-link-decline")
                                .outline()
                                .beside_large()
                                .label(tr::device_link::decline())
                                .on_click(cx.listener(|shown, _, _, cx| shown.decline(cx))),
                        )
                        .child(
                            Button::new("device-link-accept-account")
                                .primary()
                                .large()
                                .label(tr::device_link::accept_account())
                                .on_click(cx.listener(|shown, _, _, cx| shown.accept_account(cx))),
                        ),
                )
                .into_any_element(),
            Shown::Accepted { account, .. } => crate::spoken::said(
                "device-link-accepted",
                tr::device_link::accepted_account(name_shown(
                    account.display_name.as_deref(),
                    &account.user_name,
                )),
            )
            .text_sm()
            .test_support()
            .into_any_element(),
            Shown::Approved { device_name } => crate::spoken::said(
                "device-link-approved",
                if device_name.is_empty() {
                    tr::device_link::signed_in_here()
                } else {
                    tr::device_link::approved_offer(device_name)
                },
            )
            .text_sm()
            .test_support()
            .into_any_element(),
            Shown::Failed(error) => v_flex()
                .gap_3()
                .items_start()
                .child(alert("device-link-error", error.clone(), cx))
                .child(self.new_code_button(cx))
                .into_any_element(),
            Shown::Starting | Shown::Showing { .. } | Shown::Scanned { .. } | Shown::Expired(_) => {
                let code: AnyElement = match &self.shown {
                    Shown::Scanned { device_name, .. } => crate::spoken::said(
                        "device-link-scanned",
                        tr::device_link::confirm_on_phone(device_name),
                    )
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .test_support()
                    .into_any_element(),
                    Shown::Showing {
                        drawing: Some(drawing),
                        ..
                    } => crate::qr::qr_code(
                        "device-link-code",
                        drawing.clone(),
                        tr::device_link::code_label().into(),
                        px(CODE_SIZE),
                        window,
                    )
                    .into_any_element(),
                    Shown::Expired(drawing) => div()
                        .id("device-link-expired")
                        .relative()
                        .size(px(CODE_SIZE))
                        .rounded_md()
                        .bg(tokens.surface_sunken)
                        // The spent code stays where it was, blurred under what says it is
                        // spent, so nothing scans it.
                        .children(
                            drawing
                                .as_deref()
                                .map(|drawing| crate::qr::covered_code(drawing, px(CODE_SIZE))),
                        )
                        .child(
                            v_flex()
                                .absolute()
                                .inset_0()
                                .gap_2()
                                .items_center()
                                .justify_center()
                                .child(
                                    crate::spoken::said(
                                        "device-link-expired-note",
                                        tr::device_link::expired(),
                                    )
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .test_support(),
                                )
                                .child(self.new_code_button(cx)),
                        )
                        .into_any_element(),
                    _ => v_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            waiting::waiting("device-link-making", tr::device_link::making())
                                .child(waiting::skeleton().size(px(CODE_SIZE)).rounded_md()),
                        )
                        .into_any_element(),
                };
                let showing = match &self.shown {
                    Shown::Showing { link, .. } => Some(link),
                    _ => None,
                };
                let user_code = showing.and_then(|link| link.code.clone());
                let seconds_left = showing.map(|link| {
                    let left = link.expires_at.timestamp_millis() - self.client.server_now_ms();
                    u64::try_from(left.max(0)).unwrap_or(0).div_ceil(1000)
                });
                v_flex()
                    .gap_3()
                    .child(hint(
                        if offering {
                            tr::device_link::offer_hint()
                        } else {
                            tr::device_link::request_hint()
                        },
                        cx,
                    ))
                    .child(caution(
                        "device-link-secret",
                        tr::device_link::code_is_secret(),
                        cx,
                    ))
                    .child(h_flex().justify_center().child(code))
                    .children(user_code.map(|code| {
                        v_flex()
                            .gap_1()
                            .items_center()
                            .child(hint(tr::device_link::user_code_hint(), cx).text_center())
                            .child(
                                crate::spoken::said("device-link-user-code", code)
                                    .code_font(cx)
                                    .text_2xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .tracking_widest()
                                    .test_support(),
                            )
                    }))
                    .children(seconds_left.map(|seconds| {
                        hint(tr::device_link::expires_in(i18n::number(seconds)), cx)
                            .text_xs()
                            .text_center()
                    }))
                    .into_any_element()
            }
        };
        div().id("device-link").child(body)
    }
}

/// Typing a user code (`TypeDeviceLinkCode`); once taken, the dialog goes on as that code's
/// screen. Input that cannot be a code is refused here, unsent, since the deployment counts
/// every code that matches nothing against whoever typed it.
pub struct Typing {
    client: Client,
    io: Io,
    input: Entity<InputState>,
    error: Option<String>,
    pending: bool,
    taken: Option<Entity<Taking>>,
    _input: Subscription,
}

impl Typing {
    fn new(client: Client, io: Io, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .spell_check(false)
                .placeholder(tr::device_link::type_placeholder())
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(
            &input,
            window,
            |typing, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => typing.submit(window, cx),
                InputEvent::Change => {
                    if typing.error.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        Typing {
            client,
            io,
            input,
            error: None,
            pending: false,
            taken: None,
            _input: events,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let Some(code) = normalize_user_code(&self.input.read(cx).value()) else {
            self.error = Some(tr::device_link::type_malformed());
            cx.notify();
            return;
        };
        self.pending = true;
        cx.notify();
        let (client, io) = (self.client.clone(), self.io.clone());
        cx.spawn_in(window, async move |typing, cx| {
            let name = this_device_name();
            let entered = with_reauth(
                &client,
                &io,
                || client.enter_device_link_code(&code, &name),
                cx,
            )
            .await;
            let _ = typing.update_in(cx, |typing, window, cx| {
                typing.pending = false;
                match entered {
                    Ok(Some(taken)) => {
                        let (client, io) = (typing.client.clone(), typing.io.clone());
                        let server = client.base_url().to_owned();
                        let id = taken.id.clone();
                        typing.taken = Some(cx.new(|cx| {
                            Taking::new(client, io, server, id, Some(taken), true, window, cx)
                        }));
                    }
                    Ok(None) => typing.error = Some(tr::device_link::not_verified()),
                    Err(error) => {
                        typing.error = Some(failure_text(&error, typing.client.base_url()))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Typing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(taken) = &self.taken {
            return taken.clone().into_any_element();
        }
        let signed_in = self.client.session().is_some();
        v_flex()
            .id("device-link-typing")
            .gap_3()
            .child(hint(
                if signed_in {
                    tr::device_link::type_hint_signed_in()
                } else {
                    tr::device_link::type_hint_signed_out()
                },
                cx,
            ))
            .child(labelled(
                tr::device_link::type_field().into(),
                Input::new(&self.input)
                    .code_font(cx)
                    .tracking_widest()
                    .aria_label(tr::device_link::type_field()),
            ))
            .children(failed("device-link-type-error", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("device-link-type-submit")
                        .primary()
                        .large()
                        .label(tr::device_link::type_submit())
                        .disabled(self.pending)
                        .on_click(cx.listener(|typing, _, window, cx| typing.submit(window, cx))),
                ),
            )
            .into_any_element()
    }
}

enum Taken {
    Reading,
    /// Signed in: a device asks to be signed in to this account.
    Confirm {
        device_name: String,
        typed: bool,
    },
    Approved {
        device_name: String,
        typed: bool,
    },
    /// Signed out: waiting for the device offering its account to confirm this one.
    Waiting {
        account: String,
    },
    Failed(String),
}

/// A sign-in code this device took, by typing it or opening it as a link (`DeviceLinkScreen`).
/// Signed in, a device asks for this account: it is named, with a warning that a stranger's
/// code is a trap, and signed in only when confirmed. Signed out, a device offers its account,
/// and this one waits for it to confirm, then is signed in.
pub struct Taking {
    client: Client,
    id: String,
    taken: Taken,
    /// Whether it is shown in a dialog, which leaving closes.
    in_dialog: bool,
    _working: Option<Task<()>>,
}

/// Told by a [`Taking`] shown in place of the sign-in forms once its person leaves it.
pub struct Left;

impl EventEmitter<Left> for Taking {}

impl Taking {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        io: Io,
        server: String,
        id: String,
        taken: Option<DeviceLinkTaken>,
        in_dialog: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let elsewhere = server != client.base_url();
        let mut taking = Taking {
            client: client.clone(),
            id: id.clone(),
            taken: Taken::Reading,
            in_dialog,
            _working: None,
        };
        if elsewhere {
            taking.taken = Taken::Failed(tr::device_link::wrong_server(
                host_of(&server),
                host_of(client.base_url()),
            ));
            return taking;
        }
        match taken {
            Some(taken) => taking.took(taken, true, window, cx),
            None => {
                taking._working = Some(cx.spawn_in(window, async move |taking, cx| {
                    let name = this_device_name();
                    let scanned =
                        with_reauth(&client, &io, || client.scan_device_link(&id, &name), cx).await;
                    let _ = taking.update_in(cx, |taking, window, cx| {
                        match scanned {
                            Ok(Some(taken)) => taking.took(taken, false, window, cx),
                            Ok(None) => {
                                taking.taken = Taken::Failed(tr::device_link::not_verified())
                            }
                            Err(error) => {
                                taking.taken =
                                    Taken::Failed(if error.is(ProblemCode::Unauthorized) {
                                        tr::device_link::needs_signed_in_phone()
                                    } else {
                                        failure_text(&error, taking.client.base_url())
                                    })
                            }
                        }
                        cx.notify();
                    });
                }));
            }
        }
        taking
    }

    fn took(
        &mut self,
        taken: DeviceLinkTaken,
        typed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let signed_in = self.client.session().is_some();
        let DeviceLinkTaken { scan, verifier, .. } = taken;
        match (scan.kind, verifier) {
            (DeviceLinkKind::Request, _) if signed_in => {
                self.taken = Taken::Confirm {
                    device_name: scan.device_name.unwrap_or_default(),
                    typed,
                }
            }
            (DeviceLinkKind::Offer, Some(verifier)) => {
                self.taken = Taken::Waiting {
                    account: match (scan.display_name.as_deref(), scan.user_name.as_deref()) {
                        (display, Some(user_name)) => name_shown(display, user_name).to_owned(),
                        (display, None) => display.unwrap_or_default().trim().to_owned(),
                    },
                };
                self.wait(verifier, window, cx);
            }
            _ => self.taken = Taken::Failed(tr::device_link::needs_signed_in_phone()),
        }
    }

    /// Claims until the device offering its account confirms this one, each claim waiting for
    /// the code to move on from what was last heard. The claims are [`paced`].
    fn wait(&mut self, verifier: String, window: &mut Window, cx: &mut Context<Self>) {
        let (client, id) = (self.client.clone(), self.id.clone());
        self._working = Some(cx.spawn_in(window, async move |taking, cx| {
            let executor = cx.background_executor().clone();
            // This device took the code, so it stands scanned.
            let mut heard = Some(DeviceLinkStatus::Scanned);
            paced(&executor, async || {
                match client.claim_device_link(&id, &verifier, None, heard).await {
                    // The session is stored, and the root shows the app in this screen's place.
                    Ok(DeviceLinkClaimed::SignedIn) => false,
                    Ok(DeviceLinkClaimed::Waiting) => {
                        heard = Some(DeviceLinkStatus::Waiting);
                        true
                    }
                    Ok(DeviceLinkClaimed::Scanned { .. }) => {
                        heard = Some(DeviceLinkStatus::Scanned);
                        true
                    }
                    Ok(DeviceLinkClaimed::ConfirmAccount(_)) => {
                        heard = None;
                        true
                    }
                    Err(error) => {
                        let _ = taking.update(cx, |taking, cx| {
                            taking.taken = Taken::Failed(failure_text(&error, client.base_url()));
                            cx.notify();
                        });
                        false
                    }
                }
            })
            .await;
        }));
    }

    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Taken::Confirm { device_name, typed } = &self.taken else {
            return;
        };
        let (client, id, device_name, typed) = (
            self.client.clone(),
            self.id.clone(),
            device_name.clone(),
            *typed,
        );
        self._working = Some(cx.spawn_in(window, async move |taking, cx| {
            let approved = client.approve_device_link(&id).await;
            let _ = taking.update(cx, |taking, cx| {
                taking.taken = match approved {
                    Ok(()) => Taken::Approved { device_name, typed },
                    Err(error) => Taken::Failed(failure_text(&error, client.base_url())),
                };
                cx.notify();
            });
        }));
    }

    /// Leaves the screen, cancelling the code when `cancel` says so.
    fn leave(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        if cancel {
            let (client, id) = (self.client.clone(), self.id.clone());
            cx.spawn(async move |_, _| {
                let _ = client.cancel_device_link(&id).await;
            })
            .detach();
        }
        if self.in_dialog {
            window.close_dialog(cx);
        } else {
            cx.emit(Left);
        }
    }

    fn leave_button(
        &self,
        id: &'static str,
        label: String,
        primary: bool,
        cancel: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let button = Button::new(id).label(label);
        let button = if primary {
            button.primary().large()
        } else {
            button.outline()
        };
        button.on_click(cx.listener(move |taking, _, window, cx| taking.leave(cancel, window, cx)))
    }
}

impl Render for Taking {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.taken {
            Taken::Reading => waiting::waiting("device-link-reading", tr::device_link::reading())
                .w_full()
                .gap_3()
                .child(waiting::skeleton().h(px(20.)).w(relative(0.75)))
                .child(waiting::skeleton().h(px(64.)).w_full().rounded_md())
                .into_any_element(),
            Taken::Confirm { device_name, .. } => v_flex()
                .gap_3()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr::device_link::confirm_request(device_name)),
                )
                .child(caution(
                    "device-link-request-warning",
                    tr::device_link::confirm_request_warning(),
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            self.leave_button(
                                "device-link-decline",
                                tr::device_link::decline(),
                                false,
                                true,
                                cx,
                            )
                            .beside_large(),
                        )
                        .child(
                            Button::new("device-link-approve")
                                .primary()
                                .large()
                                .label(tr::device_link::approve())
                                .on_click(
                                    cx.listener(|taking, _, window, cx| taking.approve(window, cx)),
                                ),
                        ),
                )
                .into_any_element(),
            Taken::Approved { device_name, typed } => v_flex()
                .gap_3()
                .child(
                    crate::spoken::said(
                        "device-link-approved",
                        if *typed {
                            tr::device_link::approved_typed_request(device_name)
                        } else {
                            tr::device_link::approved_request(device_name)
                        },
                    )
                    .test_support(),
                )
                .child(h_flex().justify_end().child(self.leave_button(
                    "device-link-done",
                    tr::device_link::done(),
                    true,
                    false,
                    cx,
                )))
                .into_any_element(),
            Taken::Waiting { account, .. } => v_flex()
                .gap_3()
                .child(
                    crate::spoken::said(
                        "device-link-waiting",
                        tr::device_link::waiting_for_computer(account),
                    )
                    .test_support(),
                )
                .child(h_flex().justify_end().child(self.leave_button(
                    "device-link-cancel",
                    tr::device_link::cancel(),
                    false,
                    true,
                    cx,
                )))
                .into_any_element(),
            Taken::Failed(error) => v_flex()
                .gap_3()
                .child(alert("device-link-error", error.clone(), cx))
                .child(h_flex().justify_end().child(self.leave_button(
                    "device-link-back",
                    tr::device_link::back(),
                    false,
                    false,
                    cx,
                )))
                .into_any_element(),
        };
        div().id("device-link-taken").child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::paced;
    use aspen_client_core::device_link::POLL_INTERVAL;
    use gpui_kit::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    /// A read answered at once is followed by the next only once `POLL_INTERVAL` has passed since
    /// it began, and a read held longer than that, as a long-poll is, is followed at once.
    #[gpui_kit::test]
    fn reads_begin_a_poll_interval_apart_and_a_held_read_is_followed_at_once(
        cx: &mut TestAppContext,
    ) {
        const MILLI: Duration = Duration::from_millis(1);
        let executor = cx.executor();
        let began: Rc<RefCell<Vec<Instant>>> = Rc::default();
        let ended: Rc<RefCell<Vec<Instant>>> = Rc::default();
        cx.spawn({
            let (executor, began, ended) = (executor.clone(), began.clone(), ended.clone());
            async move |_| {
                paced(&executor, async || {
                    let run = began.borrow().len();
                    began.borrow_mut().push(executor.now());
                    if run == 1 {
                        executor.timer(3 * POLL_INTERVAL).await;
                    }
                    ended.borrow_mut().push(executor.now());
                    run < 2
                })
                .await;
            }
        })
        .detach();

        cx.run_until_parked();
        let start = began.borrow()[0];
        assert_eq!(*ended.borrow(), vec![start]);
        executor.advance_clock(POLL_INTERVAL - MILLI);
        cx.run_until_parked();
        assert_eq!(
            began.borrow().len(),
            1,
            "a read answered at once is not followed early"
        );
        executor.advance_clock(MILLI);
        cx.run_until_parked();
        assert_eq!(began.borrow().len(), 2);
        assert_eq!(began.borrow()[1] - start, POLL_INTERVAL);

        executor.advance_clock(3 * POLL_INTERVAL);
        cx.run_until_parked();
        assert_eq!(ended.borrow()[1] - began.borrow()[1], 3 * POLL_INTERVAL);
        assert_eq!(began.borrow().len(), 3);
        assert_eq!(
            began.borrow()[2],
            ended.borrow()[1],
            "a read held past the interval is followed at once"
        );

        executor.advance_clock(10 * POLL_INTERVAL);
        cx.run_until_parked();
        assert_eq!(
            began.borrow().len(),
            3,
            "a read answering false ends the reads"
        );
    }
}
