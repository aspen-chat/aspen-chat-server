//! What a message carries besides its text (`MessageMedia` in `Attachments.tsx`): its pictures,
//! up to [`INLINE_IMAGE_LIMIT`] of them and then a `+N` tile that opens the gallery on the rest,
//! its videos by their posters, its text and code files by their first lines, and every other
//! file as a chip; then the pictures its links' previews found. Which is which, and where each
//! is read from, is `aspen_client_core::media`'s to decide.
//!
//! A picture shows the server's smaller copy where there is one and its original where there is
//! not or the copy fails; one whose size is known keeps exactly its room while it loads, and one
//! whose size is not keeps a square until it arrives. An attachment its uploader marked a spoiler
//! is covered until the reader reveals it: a picture or a poster by a blur of itself, anything
//! else by a plain cover, each keeping its room. A right click on an attachment offers its own
//! actions before the message's. Playing a video opens it in the system's browser.

use crate::copy_id::{CopyIdButton, IdThing};
use crate::files;
use crate::fonts::CodeFont;
use crate::icons::{Icon, Weight};
use crate::media::{Fit, Head, Media, Seen, Waits};
use crate::named_menu::{NamedContextMenu as _, NamedHeldMenu as _};
#[cfg(calls)]
use crate::players;
use crate::sideways::Sideways;
use crate::spoiler::SpoilerCover;
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_core::groups;
use aspen_client_core::i18n::tr;
use aspen_client_core::media::{
    self as sorting, Held, INLINE_IMAGE_LIMIT, MAX_PICTURE_HEIGHT, Picture, Shown, Sorted,
    TextFile, kept_room, split_inline,
};
#[cfg(calls)]
use aspen_client_core::preferences::DeviceChoice;
use aspen_client_core::store::{Missing, RecordStore};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::AttachmentId;
use aspen_wire::message_enum::Message;
use futures::FutureExt as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;

/// The room a picture of unknown size keeps until it arrives (`h-48 w-48`), and the `+N` tile's
/// side (`h-32 w-32`).
const GUESSED_SIDE: Rems = rems(12.);
const MORE_SIDE: Rems = rems(8.);

/// What the view showing a message does when one of its files asks.
#[derive(Clone)]
pub enum MediaAction {
    /// The reader revealed the attachment, a spoiler.
    Reveal(AttachmentId),
    /// Opens the gallery on `pictures`, at the one at `at`.
    View {
        pictures: Rc<Vec<Picture>>,
        at: usize,
    },
    /// Asks to take the attachment off the message, named as it is shown.
    Remove {
        attachment: AttachmentId,
        name: String,
    },
}

pub type OnMedia = Rc<dyn Fn(MediaAction, &mut Window, &mut App)>;

/// Adds the message's own actions to a menu, after the attachment's.
pub type MessageMenu = Rc<dyn Fn(PopupMenu) -> PopupMenu>;

/// Opens the sheet of the message's own actions.
pub type MoreActions = Rc<dyn Fn(&mut Window, &mut App)>;

/// What drawing a message's files needs.
pub struct MediaDrawing<'a> {
    pub message: &'a Message,
    pub io: &'a Io,
    /// The width the message's column gives its pictures, in logical pixels.
    pub column: f32,
    /// The spoilers the reader has revealed while the message is shown.
    pub revealed: &'a HashSet<AttachmentId>,
    /// Whether the reader may take attachments off the message: its author, or someone who may
    /// manage messages here.
    pub may_remove: bool,
    pub on_media: OnMedia,
    pub message_menu: MessageMenu,
    /// Where the message has a sheet of its actions, what opens it from the menu of a finger held
    /// on an attachment (`OpenMessageActionsContext`).
    pub more_actions: Option<MoreActions>,
    /// Where the row notes the files it is waiting on, so it is laid out again when they come.
    pub waits: &'a Waits,
    /// Whether each file offers to copy its id: while the ID wizard is on (`copy_id::on`).
    pub ids: bool,
    /// The view drawing the message, which the players of its sounds and videos belong to.
    #[cfg(calls)]
    pub owner: AnyWeakEntity,
    /// The speaker its sounds and videos play through (`sounds::media_output`).
    #[cfg(calls)]
    pub output: DeviceChoice,
}

/// How the store holds each of `message`'s attachments, asking for those it lacks.
fn held<'a>(
    message: &Message,
    store: &'a RecordStore,
    sync: Option<&Sync>,
) -> Vec<(AttachmentId, Held<'a>)> {
    message
        .attachments
        .iter()
        .map(|id| {
            let held = match store.attachment(*id) {
                Some(record) => Held::Record(record),
                None if store.missing(Missing::Attachment(*id)) => Held::Missing,
                None => {
                    if let Some(sync) = sync {
                        sync.ensure_attachment(*id);
                    }
                    Held::Coming
                }
            };
            (*id, held)
        })
        .collect()
}

/// What a message's files and link previews come to, for drawing and for its height.
pub struct Contents {
    pub sorted: Sorted,
    /// The previews drawn as cards, each with whether it is covered as a spoiler's.
    pub cards: Vec<(aspen_wire::link_preview::LinkPreview, bool)>,
    /// Whether the message is nothing but links shown as pictures, so its text is left out.
    pub picture_only: bool,
}

/// Sorts `message`'s files and link previews; `sync`, where given, is asked for the records
/// the store lacks.
pub fn contents(
    message: &Message,
    store: &RecordStore,
    sync: Option<&Sync>,
    loopback: bool,
) -> Contents {
    let links = sorting::link_pictures(&message.content, &message.link_previews, loopback);
    Contents {
        sorted: sorting::sort(&held(message, store, sync), links.pictures, loopback),
        cards: links.cards,
        picture_only: links.picture_only,
    }
}

/// What `contents` holds, as far as a message's height goes: its pictures at their sizes, and a
/// file's row for everything else.
pub fn measured(contents: &Contents) -> (Vec<groups::Picture>, usize) {
    let (shown, more) = split_inline(&contents.sorted.pictures);
    let mut pictures: Vec<groups::Picture> = shown
        .iter()
        .map(|picture| {
            let (width, height) = shown_size(picture);
            groups::Picture {
                width: width.map(|width| width as f32),
                height: height.map(|height| height as f32),
            }
        })
        .collect();
    for video in &contents.sorted.videos {
        pictures.push(groups::Picture {
            width: video.preview.as_ref().map(|preview| preview.width as f32),
            height: video.preview.as_ref().map(|preview| preview.height as f32),
        });
    }
    let Sorted {
        files,
        texts,
        sounds,
        unavailable,
        coming,
        ..
    } = &contents.sorted;
    // A text file's lines, or an attachment whose record is on its way, are counted as a
    // picture of unknown size, about the room either keeps.
    for _ in texts.iter().map(|_| ()).chain(coming.iter().map(|_| ())) {
        pictures.push(groups::Picture::default());
    }
    let rows = files.len() + sounds.len() + unavailable.len() + usize::from(more > 0);
    (pictures, rows)
}

/// The size a picture is drawn inline at before it loads: its copy's, where it shows the copy.
fn shown_size(picture: &Picture) -> (Option<u32>, Option<u32>) {
    match &picture.preview {
        Some(preview) => (Some(preview.width), Some(preview.height)),
        None => (picture.width, picture.height),
    }
}

/// Draws a message's files, or `None` when it has none.
pub fn draw(drawing: &MediaDrawing, contents: &Contents, cx: &App) -> Option<AnyElement> {
    let sorted = &contents.sorted;
    let Sorted {
        pictures,
        files,
        texts,
        videos,
        sounds,
        unavailable,
        coming,
    } = sorted;
    if pictures.is_empty()
        && files.is_empty()
        && texts.is_empty()
        && videos.is_empty()
        && sounds.is_empty()
        && unavailable.is_empty()
        && coming.is_empty()
    {
        return None;
    }
    let theme = cx.theme();
    let (shown, more) = split_inline(pictures);
    let all = Rc::new(pictures.clone());
    let mut items: Vec<AnyElement> = Vec::new();
    for id in coming {
        items.push(
            div()
                .id(SharedString::from(format!("coming-{}", id.0)))
                .role(Role::ListItem)
                .aria_label(tr::loading())
                .aria_busy(true)
                .max_w_full()
                .child(
                    waiting::skeleton()
                        .w(rems(16.))
                        .h(rems(12.))
                        .max_w_full()
                        .rounded_md(),
                )
                .test_support()
                .into_any_element(),
        );
    }
    for id in unavailable {
        items.push(
            div()
                .id(SharedString::from(format!("unavailable-{}", id.0)))
                .role(Role::ListItem)
                .text_sm()
                .text_color(theme.muted_foreground)
                .aria_label(tr::attachment_unavailable())
                .child(tr::attachment_unavailable())
                .test_support()
                .into_any_element(),
        );
    }
    for file in files {
        let chip = beside(
            chip(drawing, file, cx),
            controls(drawing, file.id, false, cx),
        );
        items.push(item(drawing, file, chip));
    }
    for sound in sounds {
        let player = beside(
            sound_player(drawing, sound, cx),
            controls(drawing, sound.id, false, cx),
        );
        items.push(item(drawing, sound, player));
    }
    for text in texts {
        let card = text_card(drawing, text, cx);
        items.push(item(drawing, &text.file, card));
    }
    for video in videos {
        let poster = video_poster(drawing, video, cx);
        let poster = match video.preview {
            Some(_) => over(poster, controls(drawing, video.id, true, cx), cx),
            None => beside(poster, controls(drawing, video.id, false, cx)),
        };
        items.push(item(drawing, video, poster));
    }
    for (at, picture) in shown.iter().enumerate() {
        items.push(picture_item(drawing, &all, at, picture, cx));
    }
    if more > 0 {
        let (on_media, all) = (drawing.on_media.clone(), all.clone());
        let tile = Button::new("more-pictures")
            .outline()
            .w(MORE_SIDE)
            .h(MORE_SIDE)
            .rounded(px(6.))
            .accessibility_label(tr::view_all_images(pictures.len() as u64))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(tr::more_images(more as u64)),
            )
            .on_click(move |_, window, cx| {
                on_media(
                    MediaAction::View {
                        pictures: all.clone(),
                        at: INLINE_IMAGE_LIMIT,
                    },
                    window,
                    cx,
                )
            });
        items.push(
            div()
                .id("more-pictures-item")
                .role(Role::ListItem)
                .child(tile)
                .test_support()
                .into_any_element(),
        );
    }
    Some(
        h_flex()
            .id("attachments")
            .role(Role::List)
            .aria_label(tr::attachments_label())
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .mt_1()
            .flex_wrap()
            .items_start()
            .gap_2()
            .children(items)
            .test_support()
            .into_any_element(),
    )
}

/// An attachment as an item of the message's list, offering its own actions on a right click
/// before the message's, and on a touch screen to a finger held on it, alone (`FileItem`,
/// `AttachmentMenu.tsx`). Covered as a spoiler, a right click offers the message's alone, and a
/// held finger the file's still, under a name that does not say what it is.
fn item(drawing: &MediaDrawing, file: &Shown, contents: AnyElement) -> AnyElement {
    let menu = Rc::new(FileMenu {
        url: file.download_url.clone(),
        name: file.file_name.clone(),
        attachment: drawing.may_remove.then_some(file.id),
        io: drawing.io.clone(),
        on_media: drawing.on_media.clone(),
        message_menu: drawing.message_menu.clone(),
        more_actions: drawing.more_actions.clone(),
    });
    let touch = crate::layout::touch_only();
    let item = div()
        .id(SharedString::from(format!("attachment-{}", file.id.0)))
        .role(Role::ListItem)
        .relative()
        .min_w_0()
        .max_w_full()
        .when(touch, |item| {
            item.aria_description(tr::attachment_menu::long_press())
        })
        .child(contents)
        .test_support();
    let name = if !covered(drawing, file) {
        file.file_name.clone()
    } else if touch {
        tr::attachment_menu::label().to_string()
    } else {
        return item.into_any_element();
    };
    let held = menu.clone();
    item.named_context_menu(name, move |popup, _, _| menu.menu(popup))
        .when(touch, |item| {
            item.named_held_menu(tr::attachment_menu::label(), move |popup, _, _| {
                held.held(popup)
            })
        })
        .into_any_element()
}

/// A file's own actions: opening the original, saving it, copying its address, and taking it
/// off the message.
struct FileMenu {
    url: String,
    name: String,
    /// The attachment, where the reader may take it off the message.
    attachment: Option<AttachmentId>,
    io: Io,
    on_media: OnMedia,
    message_menu: MessageMenu,
    more_actions: Option<MoreActions>,
}

impl FileMenu {
    /// For a right click: the file's actions, then its message's.
    fn menu(&self, popup: PopupMenu) -> PopupMenu {
        (self.message_menu)(self.own(popup).separator())
    }

    /// For a finger held on the file: its actions, and the way to its message's.
    fn held(&self, popup: PopupMenu) -> PopupMenu {
        more_options(self.own(popup), self.more_actions.as_ref())
    }

    fn own(&self, popup: PopupMenu) -> PopupMenu {
        let (open, save, copy) = (self.url.clone(), self.url.clone(), self.url.clone());
        let (io, name) = (self.io.clone(), self.name.clone());
        let popup = popup
            .item(
                PopupMenuItem::new(tr::context_menu::open_original())
                    .icon(Icon::ArrowSquareOut)
                    .on_click(move |_, _, cx| cx.open_url(&open)),
            )
            .item(
                PopupMenuItem::new(tr::context_menu::save_file())
                    .icon(Icon::DownloadSimple)
                    .on_click(move |_, window, cx| {
                        files::save_from(&io, save.clone(), name.clone(), window, cx)
                    }),
            )
            .item(
                PopupMenuItem::new(tr::context_menu::copy_file_address())
                    .icon(Icon::Link)
                    .on_click(move |_, window, cx| files::copy_address(copy.clone(), window, cx)),
            );
        removing(popup, self.attachment, &self.name, &self.on_media)
    }
}

/// Adds More options to the menu of a finger held on an attachment, where its message has a sheet
/// of its own actions to open.
fn more_options(popup: PopupMenu, more_actions: Option<&MoreActions>) -> PopupMenu {
    let Some(more_actions) = more_actions.cloned() else {
        return popup;
    };
    popup.item(
        PopupMenuItem::new(tr::picture_menu::more())
            .icon(Icon::DotsThree)
            .on_click(move |_, window, cx| more_actions(window, cx)),
    )
}

/// Adds Remove attachment to a menu, for an attachment the reader may take off its message.
fn removing(
    popup: PopupMenu,
    attachment: Option<AttachmentId>,
    name: &str,
    on_media: &OnMedia,
) -> PopupMenu {
    let Some(attachment) = attachment else {
        return popup;
    };
    let (on_media, name) = (on_media.clone(), name.to_owned());
    popup.item(
        PopupMenuItem::new(tr::context_menu::remove_attachment())
            .icon(Icon::Trash)
            .danger()
            .on_click(move |_, window, cx| {
                on_media(
                    MediaAction::Remove {
                        attachment,
                        name: name.clone(),
                    },
                    window,
                    cx,
                )
            }),
    )
}

/// A file's own controls (`Attachments.tsx`'s `controls`), which stay usable over its spoiler's
/// cover: the ID wizard's copy button, while it is on. `raised` sets them on a ground of their
/// own, to lie over a picture or a card.
fn controls(
    drawing: &MediaDrawing,
    file: AttachmentId,
    raised: bool,
    cx: &App,
) -> Option<AnyElement> {
    if !drawing.ids {
        return None;
    }
    let tokens = cx.tokens();
    let button = CopyIdButton::new(
        SharedString::from(format!("copy-attachment-{}", file.0)),
        file.0,
        IdThing::Attachment,
    );
    Some(
        div()
            .flex_none()
            .rounded_md()
            .when(raised, |ground| {
                ground.bg(tokens.surface_raised.opacity(0.9)).shadow_sm()
            })
            .child(button)
            .into_any_element(),
    )
}

/// `contents` with `controls` beside it, at its end.
fn beside(contents: AnyElement, controls: Option<AnyElement>) -> AnyElement {
    match controls {
        Some(controls) => h_flex()
            .min_w_0()
            .max_w_full()
            .items_center()
            .gap_1()
            .child(contents)
            .child(controls)
            .into_any_element(),
        None => contents,
    }
}

/// `contents` with `controls` over its top end corner, whose presses are theirs alone: what lies
/// beneath is often a button itself.
fn over(contents: AnyElement, controls: Option<AnyElement>, cx: &App) -> AnyElement {
    match controls {
        Some(controls) => div()
            .relative()
            .min_w_0()
            .max_w_full()
            .child(contents)
            .child(
                h_flex()
                    .absolute()
                    .top_1()
                    .inset_e(px(4.), cx)
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(controls),
            )
            .into_any_element(),
        None => contents,
    }
}

fn covered(drawing: &MediaDrawing, file: &Shown) -> bool {
    file.spoiler && !drawing.revealed.contains(&file.id)
}

/// A file to download, which opening saves; covered as a spoiler's where it is one.
fn chip(drawing: &MediaDrawing, file: &Shown, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (io, url, name) = (
        drawing.io.clone(),
        file.download_url.clone(),
        file.file_name.clone(),
    );
    let chip = Button::new(SharedString::from(format!("file-{}", file.id.0)))
        .outline()
        .compact()
        .icon(Icon::Paperclip.sized(16.))
        .label(file.file_name.clone())
        .tooltip(file.file_name.clone())
        .when_some(file.description.clone(), |chip, description| {
            chip.accessibility_label(format!("{}, {description}", file.file_name))
        })
        .text_color(theme.link)
        .on_click(move |_, window, cx| {
            files::save_from(&io, url.clone(), name.clone(), window, cx)
        });
    if covered(drawing, file) {
        return spoiler_cover(drawing, file.id, still_chip(&file.file_name, cx))
            .compact()
            .into_any_element();
    }
    chip.into_any_element()
}

/// A sound: its player where this build plays sounds (`InlineAudio`), covered as a spoiler's
/// where it is one, and otherwise the file to save.
fn sound_player(drawing: &MediaDrawing, sound: &Shown, cx: &App) -> AnyElement {
    #[cfg(calls)]
    if players::AVAILABLE {
        if covered(drawing, sound) {
            let still = players::StillSound::new(sound, drawing.column).into_any_element();
            return spoiler_cover(drawing, sound.id, still).into_any_element();
        }
        return players::SoundPlayer::new(players::Playing {
            owner: drawing.owner.clone(),
            file: sound.clone(),
            output: drawing.output.clone(),
            column: drawing.column,
            fallback: chip(drawing, sound, cx),
        })
        .into_any_element();
    }
    chip(drawing, sound, cx)
}

/// A chip as it is drawn under a cover: its look and room.
fn still_chip(name: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .text_sm()
        .child(gpui_kit::component::Icon::new(Icon::Paperclip).size_4())
        .child(name.to_owned())
        .into_any_element()
}

/// `covered`, drawn still, under the cover of `attachment`, a spoiler ([`SpoilerCover`]).
fn spoiler_cover(
    drawing: &MediaDrawing,
    attachment: AttachmentId,
    covered: AnyElement,
) -> SpoilerCover {
    let on_media = drawing.on_media.clone();
    SpoilerCover::new(
        SharedString::from(format!("reveal-{}", attachment.0)),
        covered,
        move |window, cx| on_media(MediaAction::Reveal(attachment), window, cx),
    )
}

/// A text or code file's first lines under its chip, as a code block is drawn, ending in
/// Download to see more where the file holds more (`TextAttachment.tsx`). A few lines of
/// skeleton stand in until they arrive; a file that cannot be read, or is not text, is its chip
/// alone. Covered as a spoiler, its lines are read all the same, so revealing moves nothing.
fn text_card(drawing: &MediaDrawing, text: &TextFile, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let file = &text.file;
    let media = Media::global(cx);
    let head = media.text_head(&file.download_url, &file.mime_type, cx);
    // Under a cover the card is drawn still: its look and room, without the controls it would
    // have.
    let still = covered(drawing, file);
    let lines_id = SharedString::from(format!("lines-{}", file.id.0));
    let lines = match head {
        Head::Failed => {
            return beside(
                chip(drawing, file, cx),
                controls(drawing, file.id, false, cx),
            );
        }
        Head::Reading => {
            drawing.waits.wait(&file.download_url, drawing.message.id);
            let skeleton = waiting::skeleton().h(rems(6.)).rounded_sm();
            if still {
                div().p_2().child(skeleton).into_any_element()
            } else {
                waiting::loading(lines_id)
                    .p_2()
                    .child(skeleton)
                    .into_any_element()
            }
        }
        Head::Read(head) => {
            let shown = crate::code_colours::code_text(
                SharedString::from(head.text.trim_end_matches('\n').to_owned()),
                text.language.as_deref(),
                cx,
            );
            fn code<E: Styled + ParentElement>(lines: E, shown: StyledText, cx: &App) -> E {
                lines
                    .px_3()
                    .py_2()
                    .code_font(cx)
                    .text_size(crate::message_text::CODE)
                    .whitespace_nowrap()
                    // The lines as wide as the longest, which is what the card scrolls over.
                    .flex()
                    .child(div().flex_none().child(shown))
            }
            let lines = if still {
                code(div(), shown, cx).overflow_hidden().into_any_element()
            } else {
                code(Sideways::new(lines_id), shown, cx)
                    .role(Role::Region)
                    .aria_label(tr::text_attachment_label(&file.file_name))
                    .into_any_element()
            };
            let (io, url, name) = (
                drawing.io.clone(),
                file.download_url.clone(),
                file.file_name.clone(),
            );
            let more = head.more.then(|| {
                let row = h_flex()
                    .justify_center()
                    .p_1()
                    .border_t_1()
                    .border_color(theme.border);
                if still {
                    row.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_sm()
                            .text_color(theme.link)
                            .child(tr::download_to_see_more()),
                    )
                } else {
                    row.child(
                        Button::new(SharedString::from(format!("more-{}", file.id.0)))
                            .ghost()
                            .compact()
                            .label(tr::download_to_see_more())
                            .text_color(theme.link)
                            .on_click(move |_, window, cx| {
                                files::save_from(&io, url.clone(), name.clone(), window, cx)
                            }),
                    )
                }
            });
            v_flex().child(lines).children(more).into_any_element()
        }
    };
    let head_row = if still {
        still_chip(&file.file_name, cx)
    } else {
        // The chip alone, uncovered: the card's own cover lies over it.
        let mut uncovered = file.clone();
        uncovered.spoiler = false;
        chip(drawing, &uncovered, cx)
    };
    let card = v_flex()
        .w(rems(48.))
        .max_w_full()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .child(
            h_flex()
                .p_1()
                .gap_1()
                .border_b_1()
                .border_color(theme.border)
                .child(head_row)
                .when(!still, |row| {
                    row.children(controls(drawing, file.id, false, cx))
                }),
        )
        .child(lines)
        .into_any_element();
    if still {
        // The card's controls lie over its cover, to be used without revealing it.
        let cover = spoiler_cover(drawing, file.id, card).into_any_element();
        over(cover, controls(drawing, file.id, true, cx), cx)
    } else {
        card
    }
}

/// A video the server took a poster of: the poster at its size with a play control, which plays it
/// there. Nothing of the video itself is read before it is pressed.
fn video_poster(drawing: &MediaDrawing, video: &Shown, cx: &App) -> AnyElement {
    let Some(poster) = &video.preview else {
        return chip(drawing, video, cx);
    };
    let media = Media::global(cx);
    let (width, height) = kept_room(poster.width, poster.height, drawing.column);
    let label = video
        .description
        .clone()
        .unwrap_or_else(|| video.file_name.clone());
    let fit = Fit::contain(px(width), px(height));
    let seen = media.picture(&poster.src, fit, cx);
    if matches!(seen, Seen::Reading) {
        drawing.waits.wait(&poster.src, drawing.message.id);
    }
    let theme = cx.theme();
    let picture = |seen: Seen| match seen {
        Seen::Ready(image) => img(image)
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        Seen::Reading | Seen::Failed => div().size_full().bg(theme.muted).into_any_element(),
    };
    if covered(drawing, video) {
        let blurred = picture(media.blurred(&poster.src, fit, cx));
        let room = div().w(px(width)).h(px(height)).into_any_element();
        return spoiler_cover(drawing, video.id, room)
            .blurred(blurred)
            .into_any_element();
    }
    let url = video.download_url.clone();
    // Where the build does not play it, or cannot, the system's browser does; a browser that
    // cannot play it is offered the file instead.
    let in_browser = Button::new(SharedString::from(format!("play-{}", video.id.0)))
        .text()
        .w(px(width))
        .h(px(height))
        .rounded(px(6.))
        .accessibility_label(tr::play_video(&label))
        .child(
            poster_face(cx)
                .child(picture(seen.clone()))
                .child(play_mark()),
        )
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element();
    #[cfg(calls)]
    if players::AVAILABLE {
        let poster = match seen {
            Seen::Ready(image) => Some(image),
            Seen::Reading | Seen::Failed => None,
        };
        return players::VideoPlayer::new(
            players::Playing {
                owner: drawing.owner.clone(),
                file: video.clone(),
                output: drawing.output.clone(),
                column: drawing.column,
                fallback: if cfg!(target_family = "wasm") {
                    chip(drawing, video, cx)
                } else {
                    in_browser
                },
            },
            (width, height),
            poster,
        )
        .into_any_element();
    }
    in_browser
}

/// The frame a video's poster, and its player, are drawn in.
pub fn poster_face(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
}

/// The round play control drawn over a poster.
pub fn play_mark() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(rems(3.5))
                .rounded_full()
                .bg(gpui_kit::black().opacity(0.6))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui_kit::component::Icon::new(Icon::Play.weight(Weight::Fill))
                        .size(rems(1.75))
                        .text_color(gpui_kit::white()),
                ),
        )
}

/// One of the pictures shown inline: pressing it opens the gallery on it. `at` is its place
/// among `all`, the message's pictures.
fn picture_item(
    drawing: &MediaDrawing,
    all: &Rc<Vec<Picture>>,
    at: usize,
    picture: &Picture,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let media = Media::global(cx);
    let full = picture.shown();
    // As `kept_room` draws it: within the column, no taller than a message's pictures.
    let fit = Fit::contain(px(drawing.column), px(MAX_PICTURE_HEIGHT));
    // The copy where there is one and it has not failed, unless the original is already here.
    let original_here = matches!(media.held(full), Some(Seen::Ready(_)));
    let preview = picture
        .preview
        .as_ref()
        .filter(|_| !original_here)
        .filter(|preview| !matches!(media.picture(&preview.src, fit, cx), Seen::Failed));
    let src = preview.map_or(full, |preview| preview.src.as_str());
    let size = match preview {
        Some(preview) => Some((preview.width, preview.height)),
        None => picture.width.zip(picture.height),
    };
    let seen = media.picture(src, fit, cx);
    if let Seen::Failed = seen {
        // A link's picture that cannot be loaded shows as the link it came from; an attachment
        // is said to be unavailable.
        let failed = match picture.attachment {
            None => link_text(&picture.name, cx),
            Some(_) => div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(tr::attachment_unavailable())
                .into_any_element(),
        };
        return div()
            .id(SharedString::from(format!("picture-{at}")))
            .role(Role::ListItem)
            .child(failed)
            .test_support()
            .into_any_element();
    }
    if let Seen::Reading = seen {
        drawing.waits.wait(src, drawing.message.id);
    }
    let room = size
        .or_else(|| media.source_size(src))
        .map(|(width, height)| kept_room(width, height, drawing.column));
    let sized = |element: Div| match room {
        Some((width, height)) => element.w(px(width)).h(px(height)),
        None => element.size(GUESSED_SIDE),
    };
    let alt = picture.alt(|name| tr::image_alt(name));
    let menu_name = alt.clone();
    let covered = picture.spoiler
        && picture
            .attachment
            .is_some_and(|id| !drawing.revealed.contains(&id));
    let drawn = match (&seen, covered) {
        (Seen::Ready(_), true) => match media.blurred(src, fit, cx) {
            Seen::Ready(blurred) => img(blurred)
                .size_full()
                .object_fit(ObjectFit::Fill)
                .into_any_element(),
            Seen::Reading | Seen::Failed => div().size_full().bg(theme.muted).into_any_element(),
        },
        (Seen::Ready(image), false) => img(image.clone())
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        (Seen::Reading | Seen::Failed, _) => waiting::skeleton().size_full().into_any_element(),
    };
    let frame = sized(
        div()
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted),
    )
    .max_w_full()
    .child(drawn);
    let shown = if let Some(attachment) = picture.attachment.filter(|_| covered) {
        let room = sized(div()).into_any_element();
        spoiler_cover(drawing, attachment, room)
            .blurred(frame)
            .into_any_element()
    } else {
        let (on_media, all) = (drawing.on_media.clone(), all.clone());
        Button::new(SharedString::from(format!("open-picture-{at}")))
            .text()
            .rounded(px(6.))
            .accessibility_label(alt)
            .child(frame)
            .on_click(move |_, window, cx| {
                on_media(
                    MediaAction::View {
                        pictures: all.clone(),
                        at,
                    },
                    window,
                    cx,
                )
            })
            .into_any_element()
    };
    let item = div()
        .id(SharedString::from(format!("picture-{at}")))
        .role(Role::ListItem)
        .relative()
        .min_w_0()
        .max_w_full()
        .child(over(
            shown,
            picture
                .attachment
                .and_then(|attachment| controls(drawing, attachment, true, cx)),
            cx,
        ))
        .test_support();
    if covered {
        // The message's own actions alone, as its picture's would say what it is.
        return item.into_any_element();
    }
    let menu = Rc::new(PictureMenu {
        pictures: all.clone(),
        at,
        attachment: picture.attachment.filter(|_| drawing.may_remove),
        io: drawing.io.clone(),
        on_media: drawing.on_media.clone(),
        message_menu: drawing.message_menu.clone(),
        more_actions: drawing.more_actions.clone(),
    });
    let held = menu.clone();
    item.when(crate::layout::touch_only(), |item| {
        item.aria_description(tr::picture_menu::long_press())
    })
    .named_context_menu(menu_name, move |popup, _, _| menu.menu(popup))
    .named_held_menu(tr::picture_menu::label(), move |popup, _, _| {
        held.held(popup)
    })
    .into_any_element()
}

/// An address shown as the link it is, opening in the system's browser where it is a web page's.
fn link_text(address: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let target = aspen_client_core::safe_url::web_page_url(address);
    div()
        .id(SharedString::from(format!("link-{address}")))
        .role(Role::Link)
        .aria_label(address.to_owned())
        .text_sm()
        .text_color(theme.link)
        .underline()
        .cursor_pointer()
        .child(address.to_owned())
        .when_some(target, |link, target| {
            link.tab_index(0)
                .focus_visible(|link| link.bg(theme.muted))
                .on_click(move |_, _, cx| cx.open_url(&target))
        })
        .into_any_element()
}

/// A picture's own actions: viewing it in the gallery, saving its original, copying it, copying
/// its address, and taking it off the message.
struct PictureMenu {
    pictures: Rc<Vec<Picture>>,
    at: usize,
    attachment: Option<AttachmentId>,
    io: Io,
    on_media: OnMedia,
    message_menu: MessageMenu,
    more_actions: Option<MoreActions>,
}

impl PictureMenu {
    /// For a right click: the picture's actions, copying its address among them, then its
    /// message's.
    fn menu(&self, popup: PopupMenu) -> PopupMenu {
        let Some(picture) = self.pictures.get(self.at) else {
            return (self.message_menu)(popup);
        };
        let address = picture.src.clone();
        let popup = self.own(popup, picture).item(
            PopupMenuItem::new(tr::context_menu::copy_file_address())
                .icon(Icon::Link)
                .on_click(move |_, window, cx| files::copy_address(address.clone(), window, cx)),
        );
        let popup = removing(popup, self.attachment, &picture.name, &self.on_media);
        (self.message_menu)(popup.separator())
    }

    /// For a finger held on the picture: its actions, and the way to its message's.
    fn held(&self, popup: PopupMenu) -> PopupMenu {
        let popup = match self.pictures.get(self.at) {
            Some(picture) => {
                let popup = self.own(popup, picture);
                removing(popup, self.attachment, &picture.name, &self.on_media)
            }
            None => popup,
        };
        more_options(popup, self.more_actions.as_ref())
    }

    /// Viewing the picture, saving it, and copying it where this build can.
    fn own(&self, popup: PopupMenu, picture: &Picture) -> PopupMenu {
        let (on_view, pictures, at) = (self.on_media.clone(), self.pictures.clone(), self.at);
        let (io, src, name) = (self.io.clone(), picture.src.clone(), picture.name.clone());
        let copying = files::can_copy_pictures(&self.io)
            .then(|| (self.io.clone(), picture.shown().to_owned()));
        popup
            .item(
                PopupMenuItem::new(tr::context_menu::view_image())
                    .icon(Icon::Eye)
                    .on_click(move |_, window, cx| {
                        on_view(
                            MediaAction::View {
                                pictures: pictures.clone(),
                                at,
                            },
                            window,
                            cx,
                        )
                    }),
            )
            .item(
                PopupMenuItem::new(tr::context_menu::download_image())
                    .icon(Icon::DownloadSimple)
                    .on_click(move |_, window, cx| {
                        files::save_from(&io, src.clone(), name.clone(), window, cx)
                    }),
            )
            .when_some(copying, |popup, (io, shown)| {
                popup.item(
                    PopupMenuItem::new(tr::context_menu::copy_picture())
                        .icon(Icon::Copy)
                        .on_click(move |_, window, cx| {
                            files::copy_picture(&io, shown.clone(), window, cx)
                        }),
                )
            })
    }
}

/// Asks before taking an attachment off a message for everyone (`MessageItem.tsx`'s
/// confirmation), and shows the deployment's refusal where it refuses.
pub fn confirm_remove(
    message: aspen_wire::MessageId,
    attachment: AttachmentId,
    name: String,
    sync: &Sync,
    window: &mut Window,
    cx: &mut App,
) {
    let work: crate::manage::Send<()> = Rc::new(move |sync, ()| {
        async move { sync.remove_attachment(message, attachment).await }.boxed_local()
    });
    crate::confirm::open(
        tr::remove_sent_attachment_heading(name).into(),
        crate::confirm::Confirm::new(
            sync,
            tr::remove_sent_attachment_hint().into(),
            tr::remove_sent_attachment_action().into(),
            None,
            work,
        ),
        window,
        cx,
    );
}
