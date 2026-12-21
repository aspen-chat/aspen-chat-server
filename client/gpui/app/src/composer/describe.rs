//! The dialog that describes a file waiting to be sent (`AttachmentDescriptionButton`): what it
//! shows, for readers who cannot see it, written beneath the picture itself where there is one,
//! within the deployment's `attachmentDescriptionChars`, and kept when saved. Its X closes it
//! without saving.

use crate::media::{Fit, Media, Seen};
use aspen_client_core::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

/// The tallest the picture is drawn above the field (`max-h-64`).
const PICTURE_HEIGHT: Rems = rems(16.);

pub type OnSave = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub struct Describe {
    input: Entity<TextareaState>,
    /// Where the file's picture is read from, when it is one that can be shown.
    picture: Option<String>,
    /// The most characters a description may have, once the deployment's limits are known.
    max: Option<usize>,
    /// The description the file had as the dialog opened.
    was: String,
    on_save: OnSave,
    _input: Subscription,
}

impl crate::unsaved::Unsaved for Describe {
    fn unsaved(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim() != self.was.trim()
    }
}

impl Describe {
    pub fn new(
        description: String,
        picture: Option<String>,
        max: Option<usize>,
        on_save: OnSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(4, 10);
            let end = description.len();
            input.set_value(description.clone(), window, cx);
            input.set_selected_range(end..end, cx);
            input
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let watch = cx.subscribe_in(&input, window, |describe, input, event, window, cx| {
            if let InputEvent::Change = event {
                keep_within(input, describe.max, window, cx);
            }
        });
        if picture.is_some() {
            let arrivals = Media::global(cx).arrivals().clone();
            cx.subscribe(&arrivals, |_, _, _, cx| cx.notify()).detach();
        }
        Describe {
            input,
            picture,
            max,
            was: description,
            on_save,
            _input: watch,
        }
    }

    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        (self.on_save)(text, window, cx);
        window.close_dialog(cx);
    }
}

/// Cuts what is written in `input` to `max` characters, as a field's `maxLength` does, for a
/// textarea, whose edits a validator does not see.
pub(crate) fn keep_within(
    input: &Entity<TextareaState>,
    max: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(max) = max else {
        return;
    };
    let value = input.read(cx).value().to_string();
    if let Some((cut, _)) = value.char_indices().nth(max) {
        let kept = value[..cut].to_owned();
        input.update(cx, |input, cx| {
            input.set_value(kept, window, cx);
            input.set_selected_range(cut..cut, cx);
        });
    }
}

impl Render for Describe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // What is being described is the picture itself, so it has no text in place of it.
        let picture = self.picture.as_ref().map(|src| {
            // No taller than `PICTURE_HEIGHT`, and as wide as the dialog lets that be.
            let fit = Fit::contain(px(f32::INFINITY), PICTURE_HEIGHT);
            let drawn = match Media::global(cx).picture(src, fit, cx) {
                Seen::Ready(image) => img(image)
                    .w_full()
                    .max_h(PICTURE_HEIGHT)
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                Seen::Reading | Seen::Failed => div().h(PICTURE_HEIGHT).into_any_element(),
            };
            div()
                .w_full()
                .rounded_md()
                .overflow_hidden()
                .bg(theme.muted)
                .child(drawn)
        });
        let label = tr::attachment_description();
        v_flex()
            .gap_4()
            .children(picture)
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(label.clone()))
                    .child(Textarea::new(&self.input).aria_label(label))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(tr::attachment_description_hint()),
                    ),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("save-description")
                        .primary()
                        .large()
                        .label(tr::save())
                        .on_click(cx.listener(|describe, _, window, cx| describe.save(window, cx))),
                ),
            )
    }
}
