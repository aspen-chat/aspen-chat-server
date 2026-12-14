//! What the signed-out screens open with: the deployment's icon, a welcome naming it, and its
//! address, with a way to change it where the app can. The TypeScript client's
//! `DeploymentWelcome` and `AspenIcon`; `aspen_client_core::signed_out` decides what it shows.

use crate::saved::{LOOPBACK_PLAIN_TEXT, Saved};
use aspen_client_api::Icon;
use aspen_client_core::i18n::tr;
use aspen_client_core::layout::medium_screen;
use aspen_client_core::net::{Client, Method, Request, Transport};
use aspen_client_core::signed_out::{ProfileRead, icon_px, media_url, shown_profile, welcome_text};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

/// Aspen's icon, a tile with its own rounded corners, shown as drawn.
const ASPEN_ICON: &[u8] = include_bytes!("../../../brand/aspen-icon.svg");

/// Told when the person asks to choose another deployment.
pub struct ChangeServer;

/// The welcome to the deployment at `server`. Its profile is read each time the welcome is made,
/// so a change shows at once; until the read answers it shows the profile last read from that
/// server this run, and with none it waits rather than showing the general welcome and then the
/// deployment's own.
pub struct Welcome {
    saved: Saved,
    server: String,
    read: ProfileRead,
    /// Whether the welcome offers to change the deployment: not in a browser tab, whose
    /// deployment is the page's.
    offers_change: bool,
    /// The deployment's own icon, by where it is read from.
    icon: Option<(String, OwnIcon)>,
    _read: Task<()>,
    _icon: Option<Task<()>>,
}

#[derive(Clone)]
enum OwnIcon {
    Loading,
    Loaded(Arc<Image>),
    /// It cannot be read, or this build cannot draw it: Aspen's icon stands in for it.
    Unavailable,
}

impl EventEmitter<ChangeServer> for Welcome {}

impl Welcome {
    pub fn new(saved: Saved, client: Client, offers_change: bool, cx: &mut Context<Self>) -> Self {
        let server = client.base_url().to_owned();
        let read = cx.spawn(async move |welcome, cx| {
            let read = client.deployment_profile().await;
            let _ = welcome.update(cx, |welcome, cx| {
                welcome.read = match read {
                    Ok(profile) => {
                        welcome.saved.note_profile(&welcome.server, profile.clone());
                        ProfileRead::Read(Box::new(profile))
                    }
                    Err(error) => {
                        log::warn!("reading {}'s profile failed: {error}", welcome.server);
                        ProfileRead::Failed
                    }
                };
                cx.notify();
            });
        });
        Welcome {
            saved,
            server,
            read: ProfileRead::Reading,
            offers_change,
            icon: None,
            _read: read,
            _icon: None,
        }
    }

    /// The picture of `icon`, read when it is first wanted.
    fn own_icon(&mut self, icon: &Icon, cx: &mut Context<Self>) -> OwnIcon {
        if let Some((url, own)) = &self.icon
            && *url == icon.download_url
        {
            return own.clone();
        }
        let url = icon.download_url.clone();
        let format = ImageFormat::from_mime_type(&icon.mime_type);
        let (Some(address), Some(format)) = (media_url(&url, LOOPBACK_PLAIN_TEXT), format) else {
            log::warn!(
                "{}'s icon at {url} ({}) cannot be shown",
                self.server,
                icon.mime_type
            );
            self.icon = Some((url, OwnIcon::Unavailable));
            return OwnIcon::Unavailable;
        };
        self.icon = Some((url.clone(), OwnIcon::Loading));
        let io = self.saved.io.clone();
        self._icon = Some(cx.spawn(async move |welcome, cx| {
            let answer = io
                .send(Request {
                    method: Method::Get,
                    url: address,
                    headers: Vec::new(),
                    body: None,
                })
                .await;
            let own = match answer {
                Ok(response) if response.is_success() => {
                    OwnIcon::Loaded(Arc::new(Image::from_bytes(format, response.body)))
                }
                Ok(response) => {
                    log::warn!("reading an icon from {url} answered {}", response.status);
                    OwnIcon::Unavailable
                }
                Err(unanswered) => {
                    log::warn!("reading an icon from {url} failed: {}", unanswered.cause);
                    OwnIcon::Unavailable
                }
            };
            let _ = welcome.update(cx, |welcome, cx| {
                welcome.icon = Some((url, own));
                cx.notify();
            });
        }));
        OwnIcon::Loading
    }
}

/// Whether the window has room for the signed-out screens' icons at full size.
pub fn icon_size(window: &Window) -> Pixels {
    let viewport = window.viewport_size();
    let rem = f32::from(window.rem_size());
    // A phone's finger is the coarse pointer that makes a short window a phone's.
    let fine_pointer = !cfg!(any(target_os = "ios", target_os = "android"));
    px(icon_px(medium_screen(
        f32::from(viewport.width) / rem,
        f32::from(viewport.height) / rem,
        fine_pointer,
    )))
}

/// `text` as a paragraph that assistive technology reads, which text alone in GPUI is not. The
/// caller ends it with `test_support`, after its styles, so UI tests find it by its words.
pub fn said(id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(text.clone())
        .child(text)
}

/// Aspen's own icon at `size`, decorative: the welcome beside it says the same.
pub fn aspen_icon(size: Pixels, cx: &mut App) -> AnyElement {
    img(aspen_icon_image(cx))
        .size(size)
        .flex_none()
        .into_any_element()
}

/// Aspen's icon drawn once for every screen that shows it, at twice its largest side for screens
/// of twice the density.
struct AspenIconImage(Arc<RenderImage>);

impl Global for AspenIconImage {}

fn aspen_icon_image(cx: &mut App) -> Arc<RenderImage> {
    if let Some(icon) = cx.try_global::<AspenIconImage>() {
        return icon.0.clone();
    }
    let side = DevicePixels((2. * icon_px(true)) as i32);
    let renderer = cx.svg_renderer();
    let image = renderer
        .parse_svg(ASPEN_ICON)
        .and_then(|svg| renderer.render_parsed(&svg, SvgSize::ExactSize(size(side, side))))
        .expect("Aspen's icon draws");
    cx.set_global(AspenIconImage(image.clone()));
    image
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let last = self.saved.last_profile(&self.server);
        let shown = shown_profile(&self.read, last.as_ref());
        let side = icon_size(window);
        let icon = match shown.as_ref().map(|shown| &shown.icon) {
            // Waiting for the read, with nothing to show meanwhile.
            None => None,
            Some(None) => Some(aspen_icon(side, cx)),
            Some(Some(icon)) => Some(match self.own_icon(icon, cx) {
                // Kept room while it loads, so nothing moves when it arrives.
                OwnIcon::Loading => div().size(side).flex_none().into_any_element(),
                OwnIcon::Unavailable => aspen_icon(side, cx),
                OwnIcon::Loaded(image) => {
                    let fallback = aspen_icon_image(cx);
                    img(image)
                        .size(side)
                        .flex_none()
                        .rounded_full()
                        .object_fit(ObjectFit::Cover)
                        .with_fallback(move || img(fallback.clone()).size(side).into_any_element())
                        .into_any_element()
                }
            }),
        };
        let welcome = shown
            .as_ref()
            .map(|shown| welcome_text(shown.display_name.as_deref()));
        v_flex()
            .w_full()
            .max_w(rems(24.))
            .gap_3()
            .items_center()
            .text_center()
            .children(icon)
            .children(welcome.map(|welcome| {
                said("welcome", welcome)
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .test_support()
            }))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .items_baseline()
                    .gap_x_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        h_flex()
                            .id("server")
                            .role(Role::Label)
                            .aria_label(format!("{}: {}", tr::server_label(), self.server))
                            .flex_wrap()
                            .justify_center()
                            .child(format!("{}: ", tr::server_label()))
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .child(self.server.clone()),
                            )
                            .test_support(),
                    )
                    .when(self.offers_change, |row| {
                        row.child(
                            Button::new("change-server")
                                .link()
                                .role(Role::Button)
                                .label(tr::change_server())
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangeServer))),
                        )
                    }),
            )
    }
}
