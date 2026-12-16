//! Community settings' Emoji (`EmojiPanel.tsx`): the community's own emoji by name, each with
//! its picture. Holders of Manage custom emoji add one from a picture and a name, rename one in
//! place, and remove one, which takes its reactions with it; every member sees the list.
//!
//! A picture is prepared as `emojiPicture.ts` prepares it ([`prepare`]): a PNG, JPEG, WebP, or
//! GIF within [`EMOJI_MAX_PX`] on a side and the deployment's `customEmojiBytes` is sent as it
//! is; a larger still picture is scaled down to fit and sent as a PNG; a GIF too large is refused,
//! since scaling it would lose its frames.

use crate::custom_emoji::Glyph;
use crate::edit_profile::{pick_named_picture, within};
use crate::failure::failure_text;
use crate::manage::{failed, hint, labelled};
use crate::settings_search::{Setting, anchor};
use aspen_client_core::i18n::tr;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::limits::{LIMITS, Limits};
use aspen_wire::message_enum::CustomEmoji;
use aspen_wire::permissions::Permissions;
use aspen_wire::{CommunityId, CustomEmojiId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::{DynamicImage, ImageFormat as Format, ImageReader};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

/// The most pixels on a side of an emoji's picture, the size emoji are shown at
/// (`EMOJI_MAX_PX`).
pub const EMOJI_MAX_PX: u32 = 128;

/// The side of a row's glyph and of the add form's preview.
const SHOWN: Pixels = px(32.);

/// Why a picture cannot be an emoji (`PictureProblem`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureProblem {
    /// Not a PNG, JPEG, WebP, or GIF, or not readable as one.
    Type,
    /// Over the deployment's byte limit even scaled down.
    Size,
    /// A GIF over [`EMOJI_MAX_PX`] on a side.
    GifTooLarge,
}

impl PictureProblem {
    fn text(self) -> String {
        match self {
            PictureProblem::Type => tr::emoji_panel::picture_type(),
            PictureProblem::Size => tr::emoji_panel::picture_size(),
            PictureProblem::GifTooLarge => tr::emoji_panel::gif_too_large(EMOJI_MAX_PX.to_string()),
        }
    }
}

/// A picture ready to be uploaded as an emoji's icon.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    format: ImageFormat,
}

/// The type of the picture `bytes` holds, read from its bytes, when it is one an emoji may be.
fn kind_of(bytes: &[u8]) -> Option<(Format, ImageFormat, &'static str)> {
    match image::guess_format(bytes).ok()? {
        Format::Png => Some((Format::Png, ImageFormat::Png, "image/png")),
        Format::Jpeg => Some((Format::Jpeg, ImageFormat::Jpeg, "image/jpeg")),
        Format::WebP => Some((Format::WebP, ImageFormat::Webp, "image/webp")),
        Format::Gif => Some((Format::Gif, ImageFormat::Gif, "image/gif")),
        _ => None,
    }
}

/// `bytes` as an emoji's picture within `max_bytes`, scaled down where it can be.
pub fn prepare(bytes: Vec<u8>, max_bytes: u64) -> Result<Prepared, PictureProblem> {
    let (format, shown, mime_type) = kind_of(&bytes).ok_or(PictureProblem::Type)?;
    let (width, height) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|_| PictureProblem::Type)?;
    let fits = width <= EMOJI_MAX_PX && height <= EMOJI_MAX_PX;
    let small = bytes.len() as u64 <= max_bytes;
    if format == Format::Gif {
        return match (fits, small) {
            (false, _) => Err(PictureProblem::GifTooLarge),
            (true, false) => Err(PictureProblem::Size),
            (true, true) => Ok(Prepared {
                bytes,
                mime_type,
                format: shown,
            }),
        };
    }
    if fits && small {
        return Ok(Prepared {
            bytes,
            mime_type,
            format: shown,
        });
    }
    let decoded: DynamicImage = ImageReader::with_format(Cursor::new(&bytes), format)
        .decode()
        .map_err(|_| PictureProblem::Type)?;
    let scaled = if fits {
        decoded
    } else {
        decoded.resize(
            EMOJI_MAX_PX,
            EMOJI_MAX_PX,
            image::imageops::FilterType::Lanczos3,
        )
    };
    let mut png = Vec::new();
    scaled
        .write_to(&mut Cursor::new(&mut png), Format::Png)
        .map_err(|_| PictureProblem::Size)?;
    if png.len() as u64 > max_bytes {
        return Err(PictureProblem::Size);
    }
    Ok(Prepared {
        bytes: png,
        mime_type: "image/png",
        format: ImageFormat::Png,
    })
}

/// A first guess at an emoji's name from its picture's file name: the name less its extension,
/// each run of whitespace and colons made one `_`, at most `max_chars` characters.
fn name_from_file(file: &str, max_chars: usize) -> String {
    let stem = match file.rfind('.') {
        Some(dot) => &file[..dot],
        None => file,
    };
    let mut name = String::new();
    let mut in_run = false;
    for c in stem.chars() {
        if c.is_whitespace() || c == ':' {
            if !in_run {
                name.push('_');
            }
            in_run = true;
        } else {
            name.push(c);
            in_run = false;
        }
    }
    name.chars().take(max_chars).collect()
}

/// The picture the add form holds, with what shows it.
struct Picture {
    prepared: Prepared,
    shown: Arc<Image>,
}

/// What one row holds while it is renamed or removed.
#[derive(Default)]
struct Row {
    renaming: Option<Entity<InputState>>,
    removing: bool,
    busy: bool,
    problem: Option<String>,
    _typing: Option<Subscription>,
}

pub struct Emoji {
    sync: Sync,
    io: Io,
    community: CommunityId,
    name: Entity<InputState>,
    picture: Option<Picture>,
    problem: Option<String>,
    adding: bool,
    rows: HashMap<CustomEmojiId, Row>,
    _naming: Subscription,
}

impl Emoji {
    pub fn new(
        sync: Sync,
        io: Io,
        community: CommunityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let naming = cx.subscribe_in(&name, window, |emoji, input, event, window, cx| {
            match event {
                InputEvent::Change => {
                    let max = emoji.limits().custom_emoji_name_max_chars;
                    if let Some(cut) = within(&input.read(cx).value(), Some(max)) {
                        input.update(cx, |input, cx| input.set_value(cut, window, cx));
                    }
                }
                InputEvent::PressEnter { .. } => emoji.add(window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        Emoji {
            sync,
            io,
            community,
            name,
            picture: None,
            problem: None,
            adding: false,
            rows: HashMap::new(),
            _naming: naming,
        }
    }

    /// Whether a rename is typed and not saved.
    pub fn unsaved(&self, cx: &App) -> bool {
        let store = self.sync.store();
        self.rows.iter().any(|(id, row)| {
            row.renaming.as_ref().is_some_and(|input| {
                let typed = input.read(cx).value().trim().to_owned();
                store
                    .custom_emoji_by_id(*id)
                    .is_some_and(|emoji| typed != emoji.name)
            })
        })
    }

    /// The deployment's limits, or the built-in ones until its profile is read.
    fn limits(&self) -> Limits {
        self.sync.client().known_limits().unwrap_or(LIMITS)
    }

    fn may_manage(&self) -> bool {
        self.sync
            .store()
            .access(self.community)
            .is_some_and(|access| access.has(Permissions::MANAGE_CUSTOM_EMOJI))
    }

    fn typed_name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn name_too_short(&self, name: &str) -> bool {
        (name.chars().count() as u64) < u64::from(self.limits().custom_emoji_name_min_chars)
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picking = pick_named_picture(&self.io, window, cx);
        let limits = self.limits();
        self.problem = None;
        cx.spawn_in(window, async move |view, cx| {
            let Some((file, bytes)) = picking.await else {
                return;
            };
            let max_bytes = u64::from(limits.custom_emoji_bytes);
            let prepared = cx
                .background_spawn(async move { prepare(bytes, max_bytes) })
                .await;
            let _ = view.update_in(cx, |emoji, window, cx| {
                match prepared {
                    Err(problem) => emoji.problem = Some(problem.text()),
                    Ok(prepared) => {
                        let shown =
                            Arc::new(Image::from_bytes(prepared.format, prepared.bytes.clone()));
                        emoji.picture = Some(Picture { prepared, shown });
                        if emoji.name.read(cx).value().is_empty() {
                            let max = limits.custom_emoji_name_max_chars as usize;
                            let guess = name_from_file(&file, max);
                            emoji
                                .name
                                .update(cx, |input, cx| input.set_value(guess, window, cx));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.typed_name(cx);
        let Some(picture) = self.picture.as_ref() else {
            return;
        };
        if self.adding || self.name_too_short(&name) {
            return;
        }
        self.adding = true;
        self.problem = None;
        let (sync, community) = (self.sync.clone(), self.community);
        let (bytes, mime_type) = (picture.prepared.bytes.clone(), picture.prepared.mime_type);
        cx.spawn_in(window, async move |view, cx| {
            let added = sync
                .create_custom_emoji(community, name, bytes, mime_type)
                .await;
            let _ = view.update_in(cx, |emoji, window, cx| {
                emoji.adding = false;
                match added {
                    Ok(_) => {
                        emoji.picture = None;
                        emoji
                            .name
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    Err(error) => {
                        emoji.problem = Some(failure_text(&error, emoji.sync.client().base_url()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_renaming(
        &mut self,
        id: CustomEmojiId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |input, cx| input.set_value(name, window, cx));
        let typing = cx.subscribe_in(&input, window, move |emoji, input, event, window, cx| {
            match event {
                InputEvent::Change => {
                    let max = emoji.limits().custom_emoji_name_max_chars;
                    if let Some(cut) = within(&input.read(cx).value(), Some(max)) {
                        input.update(cx, |input, cx| input.set_value(cut, window, cx));
                    }
                }
                InputEvent::PressEnter { .. } => emoji.rename(id, window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let row = self.rows.entry(id).or_default();
        row.renaming = Some(input);
        row._typing = Some(typing);
        cx.notify();
    }

    fn stop_renaming(&mut self, id: CustomEmojiId, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(&id) {
            row.renaming = None;
            row._typing = None;
        }
        cx.notify();
    }

    fn rename(&mut self, id: CustomEmojiId, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self
            .sync
            .store()
            .custom_emoji_by_id(id)
            .map(|emoji| emoji.name.clone());
        let Some(row) = self.rows.get_mut(&id) else {
            return;
        };
        let Some(input) = row.renaming.as_ref() else {
            return;
        };
        if row.busy {
            return;
        }
        let next = input.read(cx).value().trim().to_owned();
        if Some(&next) == saved.as_ref() {
            self.stop_renaming(id, cx);
            return;
        }
        if self.name_too_short(&next) {
            return;
        }
        let row = self.rows.entry(id).or_default();
        row.busy = true;
        row.problem = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |view, cx| {
            let renamed = sync.rename_custom_emoji(id, next).await;
            let _ = view.update(cx, |emoji, cx| {
                let base_url = emoji.sync.client().base_url().to_owned();
                let row = emoji.rows.entry(id).or_default();
                row.busy = false;
                match renamed {
                    Ok(()) => {
                        row.renaming = None;
                        row._typing = None;
                    }
                    Err(error) => row.problem = Some(failure_text(&error, &base_url)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, id: CustomEmojiId, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.rows.entry(id).or_default();
        if row.busy {
            return;
        }
        row.busy = true;
        row.problem = None;
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |view, cx| {
            let removed = sync.delete_custom_emoji(id).await;
            let _ = view.update(cx, |emoji, cx| {
                match removed {
                    // The row goes with the emoji's event.
                    Ok(()) => {}
                    Err(error) => {
                        let base_url = emoji.sync.client().base_url().to_owned();
                        let row = emoji.rows.entry(id).or_default();
                        row.busy = false;
                        row.removing = false;
                        row.problem = Some(failure_text(&error, &base_url));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let name = self.typed_name(cx);
        let ready = self.picture.is_some() && !self.name_too_short(&name) && !self.adding;
        let preview = div()
            .flex_none()
            .size(SHOWN)
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .map(|frame| match &self.picture {
                Some(picture) => frame.child(
                    img(picture.shown.clone())
                        .max_w(SHOWN)
                        .max_h(SHOWN)
                        .object_fit(ObjectFit::Contain),
                ),
                None => frame.border_1().border_dashed().border_color(border),
            });
        let choose_label = match self.picture {
            None => tr::emoji_panel::choose_picture(),
            Some(_) => tr::emoji_panel::change_picture(),
        };
        let form = v_flex()
            .id("emoji-add")
            .role(Role::Group)
            .aria_label(tr::emoji_panel::add_heading())
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(border)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr::emoji_panel::add_heading()),
            )
            .child(hint(
                tr::emoji_panel::add_hint(EMOJI_MAX_PX.to_string()),
                cx,
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(
                        h_flex().gap_2().items_center().child(preview).child(
                            Button::new("emoji-choose")
                                .outline()
                                .label(choose_label)
                                .on_click(
                                    cx.listener(|emoji, _, window, cx| emoji.choose(window, cx)),
                                ),
                        ),
                    )
                    .child(div().w(px(224.)).child(labelled(
                        tr::emoji_panel::name_label().into(),
                        Input::new(&self.name).aria_label(tr::emoji_panel::name_label()),
                    )))
                    .child(
                        Button::new("emoji-add-button")
                            .outline()
                            .label(if self.adding {
                                tr::emoji_panel::adding()
                            } else {
                                tr::emoji_panel::add()
                            })
                            .disabled(!ready)
                            .on_click(cx.listener(|emoji, _, window, cx| emoji.add(window, cx))),
                    ),
            )
            .children(failed("emoji-add-failed", self.problem.clone(), cx));
        anchor(Setting::CommunityEmojiAdd, form, cx)
    }

    fn row(
        &self,
        emoji: &CustomEmoji,
        manage: bool,
        glyph: Glyph,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let id = emoji.id;
        let key = |what: &str| SharedString::from(format!("emoji-{what}-{id}"));
        let row = self.rows.get(&id);
        let renaming = row.and_then(|row| row.renaming.clone());
        let removing = row.is_some_and(|row| row.removing);
        let busy = row.is_some_and(|row| row.busy);
        let problem = row.and_then(|row| row.problem.clone());
        let spoken = glyph.spoken();
        let name_or_field = match &renaming {
            None => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(format!(":{}:", emoji.name))
                .into_any_element(),
            Some(input) => div()
                .flex_1()
                .min_w_0()
                .capture_action(cx.listener(move |emoji, _: &Escape, _, cx| {
                    cx.stop_propagation();
                    emoji.stop_renaming(id, cx);
                }))
                .child(Input::new(input).aria_label(tr::emoji_panel::name_label()))
                .into_any_element(),
        };
        let typed_short = renaming
            .as_ref()
            .is_some_and(|input| self.name_too_short(input.read(cx).value().trim()));
        let name = emoji.name.clone();
        h_flex()
            .id(key("row"))
            .test_support()
            .role(Role::ListItem)
            .aria_label(spoken)
            .flex_wrap()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(theme.secondary)
            .child(div().flex_none().size(SHOWN).child(glyph.draw(cx)))
            .child(name_or_field)
            .when(manage && !removing && renaming.is_none(), |row| {
                row.child(
                    Button::new(key("rename"))
                        .outline()
                        .small()
                        .label(tr::emoji_panel::rename())
                        .on_click(cx.listener(move |emoji, _, window, cx| {
                            emoji.start_renaming(id, name.clone(), window, cx)
                        })),
                )
                .child(
                    Button::new(key("remove"))
                        .danger()
                        .small()
                        .label(tr::emoji_panel::remove())
                        .on_click(cx.listener(move |emoji, _, _, cx| {
                            emoji.rows.entry(id).or_default().removing = true;
                            cx.notify();
                        })),
                )
            })
            .when(manage && renaming.is_some(), |row| {
                row.child(
                    Button::new(key("save"))
                        .outline()
                        .small()
                        .label(tr::emoji_panel::save())
                        .disabled(busy || typed_short)
                        .on_click(
                            cx.listener(move |emoji, _, window, cx| emoji.rename(id, window, cx)),
                        ),
                )
                .child(
                    Button::new(key("cancel-rename"))
                        .outline()
                        .small()
                        .label(tr::emoji_panel::cancel())
                        .on_click(cx.listener(move |emoji, _, _, cx| emoji.stop_renaming(id, cx))),
                )
            })
            .when(manage && removing, |row| {
                row.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .child(tr::emoji_panel::remove_confirm())
                        .child(
                            Button::new(key("remove-now"))
                                .danger()
                                .small()
                                .label(tr::emoji_panel::remove_now())
                                .disabled(busy)
                                .on_click(cx.listener(move |emoji, _, window, cx| {
                                    emoji.remove(id, window, cx)
                                })),
                        )
                        .child(
                            Button::new(key("cancel-remove"))
                                .outline()
                                .small()
                                .label(tr::emoji_panel::cancel())
                                .on_click(cx.listener(move |emoji, _, _, cx| {
                                    emoji.rows.entry(id).or_default().removing = false;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .children(failed(key("failed"), problem, cx).map(|alert| div().w_full().child(alert)))
            .into_any_element()
    }
}

impl Render for Emoji {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let manage = self.may_manage();
        let (listed, glyphs): (Vec<CustomEmoji>, Vec<Glyph>) = {
            let store = self.sync.store();
            let loopback = self.sync.client().loopback_plain_text();
            store
                .custom_emoji(self.community)
                .into_iter()
                .map(|emoji| {
                    let glyph =
                        Glyph::of(emoji.id, Some(self.community), &store, &self.sync, loopback);
                    (emoji.clone(), glyph)
                })
                .unzip()
        };
        // What a row held for an emoji since removed goes with it.
        self.rows
            .retain(|id, _| listed.iter().any(|emoji| emoji.id == *id));
        let border = cx.theme().border;
        let heading = tr::emoji_panel::list_heading(listed.len());
        let list = if listed.is_empty() {
            hint(
                if manage {
                    tr::emoji_panel::empty_manage()
                } else {
                    tr::emoji_panel::empty()
                },
                cx,
            )
            .into_any_element()
        } else {
            let rows: Vec<AnyElement> = listed
                .iter()
                .zip(glyphs)
                .map(|(emoji, glyph)| self.row(emoji, manage, glyph, cx))
                .collect();
            v_flex()
                .id("emoji-list")
                .role(Role::List)
                .aria_label(heading.clone())
                .gap_1()
                .children(rows)
                .into_any_element()
        };
        let add = manage.then(|| self.add_form(cx));
        v_flex().gap_3().children(add).child(
            v_flex()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(border)
                .child(div().font_weight(FontWeight::MEDIUM).child(heading))
                .child(list),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{EMOJI_MAX_PX, PictureProblem, name_from_file, prepare};
    use image::{DynamicImage, ImageFormat, RgbaImage};
    use std::io::Cursor;

    fn picture(side: u32, format: ImageFormat) -> Vec<u8> {
        let pixels = RgbaImage::from_fn(side, side, |x, y| {
            image::Rgba([(x * 7 % 256) as u8, (y * 13 % 256) as u8, 90, 255])
        });
        let picture = match format {
            ImageFormat::Jpeg => DynamicImage::ImageRgb8(DynamicImage::from(pixels).to_rgb8()),
            _ => DynamicImage::from(pixels),
        };
        let mut bytes = Vec::new();
        picture
            .write_to(&mut Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }

    fn dimensions(bytes: &[u8]) -> (u32, u32) {
        image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap()
    }

    #[test]
    fn a_picture_that_fits_is_sent_as_it_is() {
        let png = picture(EMOJI_MAX_PX, ImageFormat::Png);
        let prepared = prepare(png.clone(), 256 * 1024).unwrap();
        assert_eq!(prepared.mime_type, "image/png");
        assert_eq!(prepared.bytes, png);
        let jpeg = picture(40, ImageFormat::Jpeg);
        let prepared = prepare(jpeg.clone(), 256 * 1024).unwrap();
        assert_eq!(prepared.mime_type, "image/jpeg");
        assert_eq!(prepared.bytes, jpeg);
    }

    #[test]
    fn a_larger_still_picture_is_scaled_to_fit_as_a_png() {
        let jpeg = picture(EMOJI_MAX_PX + 1, ImageFormat::Jpeg);
        let prepared = prepare(jpeg, 256 * 1024).unwrap();
        assert_eq!(prepared.mime_type, "image/png");
        assert_eq!(dimensions(&prepared.bytes), (EMOJI_MAX_PX, EMOJI_MAX_PX));
    }

    #[test]
    fn a_picture_over_the_byte_limit_is_reencoded_and_refused_if_still_over() {
        // Bytes after a PNG's end are kept by the file and dropped by encoding it again.
        let png = picture(64, ImageFormat::Png);
        let mut padded = png.clone();
        padded.extend(std::iter::repeat_n(0, 10_000));
        let prepared = prepare(padded, png.len() as u64 + 100).unwrap();
        assert_eq!(prepared.mime_type, "image/png");
        assert!(prepared.bytes.len() <= png.len() + 100);
        assert_eq!(dimensions(&prepared.bytes), (64, 64));
        assert_eq!(prepare(png, 10).unwrap_err(), PictureProblem::Size);
    }

    #[test]
    fn a_gif_is_never_rescaled() {
        let small = picture(EMOJI_MAX_PX, ImageFormat::Gif);
        let prepared = prepare(small.clone(), 256 * 1024).unwrap();
        assert_eq!(prepared.mime_type, "image/gif");
        assert_eq!(prepared.bytes, small);
        let large = picture(EMOJI_MAX_PX + 1, ImageFormat::Gif);
        assert_eq!(
            prepare(large, 256 * 1024).unwrap_err(),
            PictureProblem::GifTooLarge
        );
        assert_eq!(prepare(small, 10).unwrap_err(), PictureProblem::Size);
    }

    #[test]
    fn what_is_no_picture_of_the_four_types_is_refused() {
        assert_eq!(
            prepare(b"not a picture".to_vec(), 1024).unwrap_err(),
            PictureProblem::Type
        );
        let bmp = picture(8, ImageFormat::Bmp);
        assert_eq!(prepare(bmp, 1024 * 1024).unwrap_err(), PictureProblem::Type);
    }

    #[test]
    fn a_name_is_guessed_from_the_file_name() {
        assert_eq!(name_from_file("party parrot.gif", 32), "party_parrot");
        assert_eq!(name_from_file("a: \t b.c.png", 32), "a_b.c");
        assert_eq!(name_from_file("noextension", 32), "noextension");
        assert_eq!(name_from_file("ねこ ちゃん.png", 3), "ねこ_");
        assert_eq!(name_from_file(".png", 32), "");
    }
}
