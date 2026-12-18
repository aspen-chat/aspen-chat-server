//! Editing the caller's own profile, or a bot's they own (`EditProfileDialog.tsx`): the picture,
//! display name, pronouns, status with its emoji, and bio, saved together as one merge patch of
//! what changed ([`ProfileForm::patch`]). A picture is chosen from the device and cut to a circle first
//! (`CropDialog.tsx`, [`crop`]), then uploaded as an icon the patch names.

use crate::avatar::{AvatarSize, avatar};
use crate::dialogs::{self, Enter};
use crate::emoji_picker;
use crate::failure::failure_text;
use crate::manage::{failed, hint, labelled};
use crate::media::{bgra, limits};
use crate::theme::ActiveTokens as _;
use aspen_client_core::crop::{Circle, MIN_RADIUS, fit_scale, max_radius};
use aspen_client_core::i18n::tr;
use aspen_client_core::profile::{ProfileForm, patch_is_empty};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::message_enum::User;
use aspen_wire::{IconId, UserId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{DynamicImage, ImageDecoder as _, ImageReader, RgbaImage};
use std::cell::Cell;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;

/// Opens the editor on the caller's profile as held now.
pub fn open(sync: &Sync, io: &Io, window: &mut Window, cx: &mut App) {
    open_on(sync, io, None, window, cx);
}

/// Opens the editor on the profile of `bot`, a bot the caller owns, as held now; saving goes
/// through `update_bot_profile`.
pub fn open_bot(sync: &Sync, io: &Io, bot: UserId, window: &mut Window, cx: &mut App) {
    open_on(sync, io, Some(bot), window, cx);
}

fn open_on(sync: &Sync, io: &Io, bot: Option<UserId>, window: &mut Window, cx: &mut App) {
    let Some(user) = edited(sync, bot) else {
        return;
    };
    let editor = cx.new(|cx| {
        EditProfile::new(
            sync.clone(),
            io.clone(),
            bot,
            ProfileForm::of(&user),
            aspen_client_core::identity::username(&user),
            window,
            cx,
        )
    });
    let form = editor.clone();
    let enter = Enter::submits(&editor, EditProfile::save);
    crate::unsaved::open(&form, enter, window, cx, move |dialog, _, _| {
        dialog
            .w(px(440.))
            .title(tr::profile::heading())
            .child(editor.clone())
    });
}

/// The profile the editor changes, as the store holds it now: the caller's, or `bot`'s.
fn edited(sync: &Sync, bot: Option<UserId>) -> Option<User> {
    let store = sync.store();
    match bot {
        None => store.me().cloned(),
        Some(bot) => store.user(bot).cloned(),
    }
}

/// Cuts `text` to at most `max` characters, as a field's `maxLength` would.
pub(crate) fn within(text: &str, max: Option<u32>) -> Option<String> {
    let max = max? as usize;
    (text.chars().count() > max).then(|| text.chars().take(max).collect())
}

pub struct EditProfile {
    sync: Sync,
    /// What the browser's file chooser is opened through on the web.
    io: Io,
    /// The bot whose profile this is; `None` for the caller's own.
    bot: Option<UserId>,
    /// The picture, held here as the form is and saved with the rest.
    icon: Option<IconId>,
    status_emoji: Option<String>,
    display_name: Entity<InputState>,
    pronouns: Entity<InputState>,
    status: Entity<InputState>,
    bio: Entity<TextareaState>,
    /// Reading, cutting, or uploading a picture, and why that failed.
    picturing: bool,
    picture_error: Option<String>,
    saving: bool,
    error: Option<String>,
    _events: Vec<Subscription>,
}

impl crate::unsaved::Unsaved for EditProfile {
    fn unsaved(&self, cx: &App) -> bool {
        edited(&self.sync, self.bot)
            .is_some_and(|user| !patch_is_empty(&self.form(cx).patch(&user)))
    }
}

impl EditProfile {
    fn new(
        sync: Sync,
        io: Io,
        bot: Option<UserId>,
        form: ProfileForm,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let limits = sync.client().known_limits();
        let field = |value: String,
                     placeholder: Option<String>,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                let input = InputState::new(window, cx);
                match placeholder {
                    Some(placeholder) => input.placeholder(placeholder),
                    None => input,
                }
            });
            input.update(cx, |input, cx| input.set_value(value, window, cx));
            input
        };
        let display_name = field(form.display_name.clone(), Some(name.to_owned()), window, cx);
        let pronouns = field(
            form.pronouns.clone(),
            Some(tr::profile::pronouns_placeholder()),
            window,
            cx,
        );
        let status = field(
            form.status_text.clone(),
            Some(tr::profile::status_placeholder()),
            window,
            cx,
        );
        let bio = cx.new(|cx| {
            let mut bio = TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(tr::profile::bio_placeholder());
            bio.set_value(form.bio.clone(), window, cx);
            bio
        });
        let held_to = |max: Option<u32>| {
            move |_: &mut EditProfile,
                  input: &Entity<InputState>,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<EditProfile>| {
                if matches!(event, InputEvent::Change)
                    && let Some(cut) = within(&input.read(cx).value(), max)
                {
                    input.update(cx, |input, cx| input.set_value(cut, window, cx));
                }
                cx.notify();
            }
        };
        let events = vec![
            cx.subscribe_in(
                &display_name,
                window,
                held_to(limits.map(|limits| limits.display_name_chars)),
            ),
            cx.subscribe_in(
                &pronouns,
                window,
                held_to(limits.map(|limits| limits.pronouns_chars)),
            ),
            cx.subscribe_in(
                &status,
                window,
                held_to(limits.map(|limits| limits.status_chars)),
            ),
            cx.subscribe_in(
                &bio,
                window,
                move |_, bio, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(cut) =
                            within(&bio.read(cx).value(), limits.map(|limits| limits.bio_chars))
                    {
                        bio.update(cx, |bio, cx| bio.set_value(cut, window, cx));
                    }
                    cx.notify();
                },
            ),
        ];
        EditProfile {
            sync,
            io,
            bot,
            icon: form.icon,
            status_emoji: form.status_emoji,
            display_name,
            pronouns,
            status,
            bio,
            picturing: false,
            picture_error: None,
            saving: false,
            error: None,
            _events: events,
        }
    }

    fn form(&self, cx: &App) -> ProfileForm {
        ProfileForm {
            icon: self.icon,
            display_name: self.display_name.read(cx).value().to_string(),
            pronouns: self.pronouns.read(cx).value().to_string(),
            bio: self.bio.read(cx).value().to_string(),
            status_text: self.status.read(cx).value().to_string(),
            status_emoji: self.status_emoji.clone(),
        }
    }

    /// Sends what changed, and closes once the deployment took it; nothing changed closes at once.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(user) = edited(&self.sync, self.bot) else {
            return;
        };
        let patch = self.form(cx).patch(&user);
        if patch_is_empty(&patch) {
            window.close_dialog(cx);
            return;
        }
        self.saving = true;
        self.error = None;
        let (sync, bot) = (self.sync.clone(), self.bot);
        cx.spawn_in(window, async move |editor, cx| {
            let answer = match bot {
                Some(bot) => sync.update_bot_profile(bot, &patch).await,
                None => sync.update_profile(&patch).await.map(drop),
            };
            let _ = editor.update_in(cx, |editor, window, cx| {
                editor.saving = false;
                match answer {
                    Ok(_) => window.close_dialog(cx),
                    Err(error) => {
                        editor.error = Some(failure_text(&error, editor.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks for a picture, then for the part of it to use, then uploads that as an icon for the
    /// form to name.
    fn choose_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = pick_picture(&self.io, window, cx);
        self.crop_picture(chosen, window, cx);
    }

    /// Takes the first of the files dropped on the picture as the picture to crop, as a
    /// desktop's picture fields do.
    #[cfg(not(target_family = "wasm"))]
    fn drop_picture(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        let chosen = cx.background_spawn(async move { std::fs::read(path).ok() });
        self.crop_picture(chosen, window, cx);
    }

    /// Asks for the part of the picture `chosen` reads to use, then uploads that.
    fn crop_picture(
        &mut self,
        chosen: Task<Option<Vec<u8>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.entity().downgrade();
        let sync = self.sync.clone();
        self.picture_error = None;
        cx.spawn_in(window, async move |_, cx| {
            let Some(bytes) = chosen.await else {
                return;
            };
            let _ = cx.update(|window, cx| {
                crop::open(
                    &sync,
                    bytes,
                    Rc::new(move |result, window, cx| {
                        let _ = editor.update(cx, |editor: &mut EditProfile, cx| {
                            editor.cropped(result, window, cx)
                        });
                    }),
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    /// What the crop dialog made of the picture: uploading, then an icon or why there is none.
    fn cropped(&mut self, result: crop::Cropped, _: &mut Window, cx: &mut Context<Self>) {
        match result {
            crop::Cropped::Uploading => {
                self.picturing = true;
                self.picture_error = None;
            }
            crop::Cropped::Icon(icon) => {
                self.picturing = false;
                self.icon = Some(icon);
            }
            crop::Cropped::Failed(error) => {
                self.picturing = false;
                self.picture_error = Some(error);
            }
        }
        cx.notify();
    }
}

/// The bytes of a picture the reader chooses from the device; `None` when they choose none or
/// it cannot be read.
pub(crate) fn pick_picture<V: 'static>(
    io: &Io,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Task<Option<Vec<u8>>> {
    let picking = pick_named_picture(io, window, cx);
    cx.spawn(async move |_, _| picking.await.map(|(_, bytes)| bytes))
}

/// A picture the reader chooses from the device, by its file's name and its bytes; `None` when
/// they choose none or it cannot be read.
pub(crate) fn pick_named_picture<V: 'static>(
    io: &Io,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Task<Option<(String, Vec<u8>)>> {
    #[cfg(not(target_family = "wasm"))]
    {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let _ = (io, window);
        cx.background_spawn(async move {
            let path = picked.await.ok()?.ok()??.into_iter().next()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some((name, std::fs::read(path).ok()?))
        })
    }
    #[cfg(target_family = "wasm")]
    {
        let _ = window;
        let picking = io.pick_files();
        cx.spawn(async move |_, _| {
            let file = picking.await.ok()?.into_iter().next()?;
            match file.body {
                aspen_client_core::net::FileBody::Bytes(bytes) => Some((file.name, bytes.to_vec())),
            }
        })
    }
}

impl Render for EditProfile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let shown_name = {
            let typed = self.display_name.read(cx).value().trim().to_owned();
            if typed.is_empty() {
                edited(&self.sync, self.bot)
                    .map(|user| aspen_client_core::identity::username(&user).to_owned())
                    .unwrap_or_default()
            } else {
                typed
            }
        };
        let emoji_label = match &self.status_emoji {
            None => tr::profile::pick_status_emoji(),
            Some(_) => tr::profile::change_status_emoji(),
        };
        let emoji_trigger = Button::new("status-emoji")
            .outline()
            .accessibility_label(emoji_label.clone())
            .tooltip(emoji_label.clone())
            .map(|button| match &self.status_emoji {
                Some(emoji) => button.label(emoji.clone()),
                None => button.icon(crate::icons::Icon::Smiley),
            });
        let view = cx.entity().downgrade();
        let emoji = emoji_picker::popover(
            "status-emoji-picker",
            emoji_trigger,
            emoji_label,
            self.sync.clone(),
            None,
            Rc::new(move |picked, _, cx| {
                let _ = view.update(cx, |editor: &mut EditProfile, cx| {
                    editor.status_emoji = Some(picked.reference());
                    cx.notify();
                });
            }),
        );
        let has_status = !self.status.read(cx).value().is_empty() || self.status_emoji.is_some();
        let busy = self.saving || self.picturing;
        v_flex()
            .id("edit-profile")
            .gap_4()
            .child(labelled(
                tr::profile::avatar().into(),
                h_flex()
                    .id("avatar-field")
                    .gap_3()
                    .items_center()
                    .when(!busy, |row| {
                        #[cfg(not(target_family = "wasm"))]
                        let row = row
                            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                                style.bg(tokens.accent_soft)
                            })
                            .on_drop(cx.listener(|editor, paths: &ExternalPaths, window, cx| {
                                editor.drop_picture(paths, window, cx)
                            }));
                        row
                    })
                    .child(avatar(
                        &shown_name,
                        self.icon,
                        AvatarSize::Xl,
                        &self.sync,
                        cx,
                    ))
                    .child(
                        v_flex()
                            .gap_2()
                            .items_start()
                            .child(
                                Button::new("change-avatar")
                                    .outline()
                                    .label(tr::profile::change_avatar())
                                    .disabled(busy)
                                    .on_click(cx.listener(|editor, _, window, cx| {
                                        editor.choose_picture(window, cx)
                                    })),
                            )
                            .when(self.icon.is_some(), |column| {
                                column.child(
                                    Button::new("remove-avatar")
                                        .ghost()
                                        .label(tr::profile::remove_avatar())
                                        .disabled(busy)
                                        .on_click(cx.listener(|editor, _, _, cx| {
                                            editor.icon = None;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(self.picturing, |column| {
                                column.child(hint(tr::crop::uploading(), cx))
                            }),
                    ),
            ))
            .children(failed("avatar-failed", self.picture_error.clone(), cx))
            .child(labelled(
                tr::profile::display_name().into(),
                Input::new(&self.display_name).aria_label(tr::profile::display_name()),
            ))
            .child(labelled(
                tr::profile::pronouns().into(),
                Input::new(&self.pronouns).aria_label(tr::profile::pronouns()),
            ))
            .child(labelled(
                tr::profile::status().into(),
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(emoji)
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.status).aria_label(tr::profile::status())),
                    )
                    .when(has_status, |row| {
                        row.child(
                            Button::new("clear-status")
                                .ghost()
                                .icon(crate::icons::Icon::X)
                                .accessibility_label(tr::profile::clear_status())
                                .tooltip(tr::profile::clear_status())
                                .on_click(cx.listener(|editor, _, window, cx| {
                                    editor.status_emoji = None;
                                    editor
                                        .status
                                        .update(cx, |status, cx| status.set_value("", window, cx));
                                    cx.notify();
                                })),
                        )
                    }),
            ))
            .child(labelled(
                tr::profile::bio().into(),
                Textarea::new(&self.bio).aria_label(tr::profile::bio()),
            ))
            .children(failed("profile-failed", self.error.clone(), cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("save-profile")
                        .primary()
                        .label(if self.saving {
                            tr::profile::saving()
                        } else {
                            tr::save()
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|editor, _, window, cx| editor.save(window, cx))),
                ),
            )
            .text_color(tokens.ink)
    }
}

/// Choosing the part of a picture to use as an icon (`CropDialog.tsx`): a circle the reader
/// drags anywhere inside the picture and sizes with a slider, never crossing an edge. Using it
/// cuts the square around the circle, at most [`ICON_MAX_SIZE`](aspen_client_core::crop::ICON_MAX_SIZE)
/// across, and uploads it as a PNG.
pub mod crop {
    use super::*;

    /// The largest the picture is shown at inside the dialog.
    const PREVIEW_MAX: f64 = 360.;

    /// How the crop went, told to whoever opened it.
    pub enum Cropped {
        Uploading,
        Icon(IconId),
        Failed(String),
    }

    pub type OnCropped = Rc<dyn Fn(Cropped, &mut Window, &mut App)>;

    /// A picture decoded for cutting: its pixels as it shows, turned as its orientation says,
    /// and the same scaled to the preview, in the order GPUI draws.
    struct Decoded {
        pixels: RgbaImage,
        preview: Arc<RenderImage>,
    }

    fn decode(bytes: &[u8]) -> Option<Decoded> {
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        reader.limits(limits());
        let mut decoder = reader.into_decoder().ok()?;
        let orientation = decoder.orientation().ok()?;
        let mut picture = DynamicImage::from_decoder(decoder).ok()?;
        picture.apply_orientation(orientation);
        let pixels = picture.into_rgba8();
        let (width, height) = pixels.dimensions();
        let scale = fit_scale(
            f64::from(width),
            f64::from(height),
            PREVIEW_MAX,
            PREVIEW_MAX,
        );
        let shown = image::imageops::resize(
            &pixels,
            ((f64::from(width) * scale).round() as u32).max(1),
            ((f64::from(height) * scale).round() as u32).max(1),
            image::imageops::FilterType::Triangle,
        );
        let preview = Arc::new(RenderImage::new(vec![bgra(image::Frame::new(shown))]));
        Some(Decoded { pixels, preview })
    }

    /// The square around `circle`, scaled to the icon's size, as a PNG.
    fn cut(pixels: &RgbaImage, circle: Circle) -> Option<Vec<u8>> {
        let square = circle.bounding_square();
        let (x, y) = (
            square.x.round().max(0.) as u32,
            square.y.round().max(0.) as u32,
        );
        let side = (square.size.round() as u32)
            .min(pixels.width().saturating_sub(x))
            .min(pixels.height().saturating_sub(y))
            .max(1);
        let cut = image::imageops::crop_imm(pixels, x, y, side, side).to_image();
        let size = circle.icon_size();
        let icon = if size == side {
            cut
        } else {
            image::imageops::resize(&cut, size, size, image::imageops::FilterType::Lanczos3)
        };
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(icon)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(png)
    }

    /// Opens the dialog over `bytes`, which reads them first; `on_cropped` hears the upload.
    pub fn open(
        sync: &Sync,
        bytes: Vec<u8>,
        on_cropped: OnCropped,
        window: &mut Window,
        cx: &mut App,
    ) {
        let dialog = cx.new(|cx| CropDialog::new(sync.clone(), bytes, on_cropped, window, cx));
        dialogs::open(window, cx, Enter::Nothing, move |modal, _, _| {
            modal
                .w(px(420.))
                .title(tr::crop::heading())
                .child(dialog.clone())
        });
    }

    pub struct CropDialog {
        sync: Sync,
        on_cropped: OnCropped,
        /// `None` while reading; `Some(None)` for bytes that are no picture.
        decoded: Option<Option<Rc<Decoded>>>,
        circle: Option<Circle>,
        size: Entity<SliderState>,
        /// Where the pointer took hold of the circle, from its centre, in the picture's pixels.
        grip: Option<(f64, f64)>,
        /// Where the preview was last drawn, which pointer positions are read against.
        surface: Rc<Cell<Bounds<Pixels>>>,
        _events: Vec<Subscription>,
    }

    impl CropDialog {
        fn new(
            sync: Sync,
            bytes: Vec<u8>,
            on_cropped: OnCropped,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> Self {
            let size = cx.new(|_| SliderState::new().min(MIN_RADIUS as f32).step(1.));
            let events =
                vec![
                    cx.subscribe_in(&size, window, |dialog, _, event: &SliderEvent, _, cx| {
                        let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                        if let Some(circle) = dialog.circle {
                            dialog.place(
                                Circle {
                                    radius: f64::from(value.start()),
                                    ..circle
                                },
                                cx,
                            );
                        }
                    }),
                ];
            let decoding = cx.background_spawn(async move { decode(&bytes) });
            cx.spawn_in(window, async move |dialog, cx| {
                let decoded = decoding.await.map(Rc::new);
                let _ = dialog.update_in(cx, |dialog, window, cx| {
                    if let Some(decoded) = &decoded {
                        let (width, height) = decoded.pixels.dimensions();
                        let (width, height) = (f64::from(width), f64::from(height));
                        let circle = Circle::initial(width, height);
                        dialog.size.update(cx, |size, cx| {
                            *size = SliderState::new()
                                .min(MIN_RADIUS as f32)
                                .max(max_radius(width, height) as f32)
                                .step(1.)
                                .default_value(circle.radius as f32);
                            cx.notify();
                        });
                        dialog.circle = Some(circle);
                    }
                    dialog.decoded = Some(decoded);
                    let _ = window;
                    cx.notify();
                });
            })
            .detach();
            CropDialog {
                sync,
                on_cropped,
                decoded: None,
                circle: None,
                size,
                grip: None,
                surface: Rc::default(),
                _events: events,
            }
        }

        fn dimensions(&self) -> Option<(f64, f64)> {
            let decoded = self.decoded.clone()??;
            let (width, height) = decoded.pixels.dimensions();
            Some((f64::from(width), f64::from(height)))
        }

        fn scale(&self) -> f64 {
            self.dimensions().map_or(1., |(width, height)| {
                fit_scale(width, height, PREVIEW_MAX, PREVIEW_MAX)
            })
        }

        /// Moves the circle to `circle`, held inside the picture.
        fn place(&mut self, circle: Circle, cx: &mut Context<Self>) {
            let Some((width, height)) = self.dimensions() else {
                return;
            };
            self.circle = Some(circle.clamped(width, height));
            cx.notify();
        }

        /// `position` in the picture's pixels.
        fn picture_point(&self, position: Point<Pixels>) -> (f64, f64) {
            let surface = self.surface.get();
            let scale = self.scale();
            (
                f64::from(f32::from(position.x - surface.origin.x)) / scale,
                f64::from(f32::from(position.y - surface.origin.y)) / scale,
            )
        }

        fn pressed(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
            let Some(circle) = self.circle else {
                return;
            };
            let (x, y) = self.picture_point(position);
            // A press outside the circle moves it there at once; a press inside keeps its grip.
            if (x - circle.x).hypot(y - circle.y) > circle.radius {
                self.grip = Some((0., 0.));
                self.place(Circle { x, y, ..circle }, cx);
            } else {
                self.grip = Some((x - circle.x, y - circle.y));
            }
        }

        fn dragged(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
            let (Some(circle), Some((dx, dy))) = (self.circle, self.grip) else {
                return;
            };
            let (x, y) = self.picture_point(position);
            self.place(
                Circle {
                    x: x - dx,
                    y: y - dy,
                    ..circle
                },
                cx,
            );
        }

        /// Cuts the picture, closes, and uploads the icon, telling the editor how it goes.
        fn use_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            let (Some(Some(decoded)), Some(circle)) = (self.decoded.clone(), self.circle) else {
                return;
            };
            let (sync, on_cropped) = (self.sync.clone(), self.on_cropped.clone());
            on_cropped(Cropped::Uploading, window, cx);
            window.close_dialog(cx);
            let cutting = cx.background_spawn({
                let pixels = decoded.pixels.clone();
                async move { cut(&pixels, circle) }
            });
            window
                .spawn(cx, async move |cx| {
                    let told = match cutting.await {
                        None => Cropped::Failed(tr::crop::unreadable()),
                        Some(png) => match sync.upload_icon(png, "image/png").await {
                            Ok(icon) => Cropped::Icon(icon.id),
                            Err(error) => {
                                Cropped::Failed(failure_text(&error, sync.client().base_url()))
                            }
                        },
                    };
                    let _ = cx.update(|window, cx| on_cropped(told, window, cx));
                })
                .detach();
        }
    }

    impl Render for CropDialog {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let tokens = cx.tokens();
            let body = match (&self.decoded, self.circle) {
                (None, _) => div()
                    .h(px(192.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(hint(tr::loading(), cx))
                    .into_any_element(),
                (Some(None), _) | (Some(Some(_)), None) => div()
                    .id("crop-unreadable")
                    .role(Role::Alert)
                    .text_sm()
                    .text_color(tokens.danger)
                    .child(tr::crop::unreadable())
                    .into_any_element(),
                (Some(Some(decoded)), Some(circle)) => {
                    let scale = self.scale();
                    let (width, height) = self.dimensions().unwrap_or((1., 1.));
                    let (shown_width, shown_height) =
                        (px((width * scale) as f32), px((height * scale) as f32));
                    let surface = self.surface.clone();
                    let shown = Circle {
                        x: circle.x * scale,
                        y: circle.y * scale,
                        radius: circle.radius * scale,
                    };
                    let selection = canvas(
                        move |bounds, _, _| surface.set(bounds),
                        move |bounds, _, window, _| paint_selection(bounds, shown, window),
                    )
                    .absolute()
                    .inset_0();
                    v_flex()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .id("crop-surface")
                                .role(Role::Image)
                                .aria_label(tr::crop::preview_label())
                                .relative()
                                .w(shown_width)
                                .h(shown_height)
                                .overflow_hidden()
                                .rounded_md()
                                .bg(tokens.surface_sunken)
                                .cursor_move()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|dialog, event: &MouseDownEvent, _, cx| {
                                        dialog.pressed(event.position, cx)
                                    }),
                                )
                                .on_mouse_move(cx.listener(
                                    |dialog, event: &MouseMoveEvent, _, cx| {
                                        if event.pressed_button == Some(MouseButton::Left) {
                                            dialog.dragged(event.position, cx);
                                        }
                                    },
                                ))
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|dialog, _: &MouseUpEvent, _, _| {
                                        dialog.grip = None
                                    }),
                                )
                                .child(img(decoded.preview.clone()).w(shown_width).h(shown_height))
                                .child(selection),
                        )
                        .child(
                            v_flex()
                                .w_full()
                                .gap_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(tokens.ink_muted)
                                        .child(tr::crop::size()),
                                )
                                .child(
                                    Slider::new(&self.size).accessibility_label(tr::crop::size()),
                                ),
                        )
                        .into_any_element()
                }
            };
            let usable = matches!(self.decoded, Some(Some(_)));
            v_flex()
                .gap_3()
                .child(hint(tr::crop::hint(), cx))
                .child(body)
                .child(
                    h_flex().justify_end().child(
                        Button::new("crop-use")
                            .primary()
                            .label(tr::crop::r#use())
                            .disabled(!usable)
                            .on_click(
                                cx.listener(|dialog, _, window, cx| dialog.use_it(window, cx)),
                            ),
                    ),
                )
        }
    }

    /// Dims the picture outside the circle and rings the circle, as `CropSurface` does.
    fn paint_selection(bounds: Bounds<Pixels>, circle: Circle, window: &mut Window) {
        let at = |x: f64, y: f64| {
            point(
                bounds.origin.x + px(x as f32),
                bounds.origin.y + px(y as f32),
            )
        };
        let ring = |path: &mut PathBuilder, radius: f64| {
            let radii = point(px(radius as f32), px(radius as f32));
            path.move_to(at(circle.x - radius, circle.y));
            path.arc_to(radii, px(0.), false, true, at(circle.x + radius, circle.y));
            path.arc_to(radii, px(0.), false, true, at(circle.x - radius, circle.y));
            path.close();
        };
        let mut dim = PathBuilder::fill();
        dim.move_to(bounds.origin);
        dim.line_to(bounds.top_right());
        dim.line_to(bounds.bottom_right());
        dim.line_to(bounds.bottom_left());
        dim.close();
        ring(&mut dim, circle.radius);
        if let Ok(dim) = dim.build() {
            window.paint_path(dim, hsla(0., 0., 0., 0.55));
        }
        let mut edge = PathBuilder::stroke(px(2.));
        ring(&mut edge, circle.radius);
        if let Ok(edge) = edge.build() {
            window.paint_path(edge, white());
        }
    }
}
