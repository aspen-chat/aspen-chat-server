//! A labelled slider whose choice is made when its thumb is let go (`StepSlider.tsx` and
//! `MotionSpeedSlider.tsx`): over a few unevenly spaced values (text sizes, zoom factors), its
//! own value their position among them, or over an even range (the animation speed). Its value
//! is worded beside its label, and read out by assistive technology as the words it is given
//! rather than as the position, which is not the value. The choice is written when the thumb is
//! let go, or with each key press, not as it moves, since what it changes may move the slider
//! itself; until then the slider shows where the thumb is, then the value chosen until it is
//! written, and afterwards what is kept, which a change from another device moves too. One write
//! is in flight at a time, and the value chosen while it is goes when it is answered, so values
//! chosen in quick succession (a key held down) are written in the order chosen and the last is
//! the one kept, and a key pressed before the deployment answers steps from the last value
//! chosen, not the value kept before it.

use crate::theme::ActiveTokens as _;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::h_flex;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::v_flex;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

/// A slider's state, held by the view it is drawn in.
pub struct StepSlider {
    state: Entity<SliderState>,
    /// Where the thumb is while it moves, before the value is chosen.
    moving: Rc<Cell<Option<f32>>>,
    /// The value last chosen, while any write of a value chosen is unanswered.
    chosen: Rc<Cell<Option<f32>>>,
    _events: Subscription,
}

/// What a slider's value is called beside it, and what assistive technology reads for it.
pub struct Value {
    words: String,
    read_out: Option<String>,
}

impl Value {
    /// `words` shown and read out alike.
    pub fn said(words: String) -> Self {
        Self {
            words,
            read_out: None,
        }
    }

    /// Reads `read_out` instead of the words shown.
    pub fn read_out(self, read_out: String) -> Self {
        Self {
            read_out: Some(read_out),
            ..self
        }
    }
}

/// Writes a value chosen, done once the write is answered, either way.
type Choose<V> = dyn Fn(&mut V, f32, &mut Window, &mut Context<V>) -> Task<()>;

/// A slider's writes of the values chosen on it, one at a time.
struct Writes<V> {
    choose: Rc<Choose<V>>,
    /// The value last chosen, until a write of it is answered.
    chosen: Rc<Cell<Option<f32>>>,
    writing: Rc<Cell<bool>>,
}

impl<V> Clone for Writes<V> {
    fn clone(&self) -> Self {
        Self {
            choose: self.choose.clone(),
            chosen: self.chosen.clone(),
            writing: self.writing.clone(),
        }
    }
}

impl<V: 'static> Writes<V> {
    /// Writes `value`, then the value chosen since, if another was.
    fn write(&self, value: f32, view: &mut V, window: &mut Window, cx: &mut Context<V>) {
        self.writing.set(true);
        let written = (self.choose)(view, value, window, cx);
        let writes = self.clone();
        cx.spawn_in(window, async move |view, cx| {
            written.await;
            writes.writing.set(false);
            let _ = view.update_in(cx, |view, window, cx| {
                match writes.chosen.get() {
                    Some(next) if next != value => writes.write(next, view, window, cx),
                    _ => writes.chosen.set(None),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl StepSlider {
    /// Over the positions of `steps` values, choosing the position the thumb is let go at.
    /// `choose` writes the value, its task done once the write is answered, either way.
    pub fn steps<V: 'static>(
        steps: usize,
        choose: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) -> Task<()> + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let last = steps.saturating_sub(1) as f32;
        Self::range(
            0.,
            last,
            1.,
            move |view, at, window, cx| {
                choose(view, at.round().clamp(0., last) as usize, window, cx)
            },
            window,
            cx,
        )
    }

    /// Over `min` to `max` in steps of `step`.
    pub fn range<V: 'static>(
        min: f32,
        max: f32,
        step: f32,
        choose: impl Fn(&mut V, f32, &mut Window, &mut Context<V>) -> Task<()> + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let state = cx.new(|_| SliderState::new().min(min).max(max).step(step));
        let moving = Rc::new(Cell::new(None));
        let chosen = Rc::new(Cell::new(None));
        let writes = Writes {
            choose: Rc::new(choose),
            chosen: chosen.clone(),
            writing: Rc::new(Cell::new(false)),
        };
        let events = cx.subscribe_in(&state, window, {
            let moving = moving.clone();
            move |view, _, event: &SliderEvent, window, cx| match event {
                SliderEvent::Change(value) => {
                    moving.set(Some(value.end()));
                    cx.notify();
                }
                SliderEvent::Release(value) => {
                    moving.set(None);
                    writes.chosen.set(Some(value.end()));
                    if !writes.writing.get() {
                        writes.write(value.end(), view, window, cx);
                    }
                    cx.notify();
                }
            }
        });
        Self {
            state,
            moving,
            chosen,
            _events: events,
        }
    }

    /// The value shown: where the thumb is while it moves, then the value chosen until its write
    /// is answered, else `kept`.
    pub fn shown(&self, kept: f32) -> f32 {
        self.moving.get().or(self.chosen.get()).unwrap_or(kept)
    }

    /// The slider at `kept` (a position for [`StepSlider::steps`]), under `label` and beside what
    /// the value shown is called, which assistive technology says with `description` after them. The
    /// caller adds what goes beneath: a preview, and `description` drawn (`manage::drawn_hint`).
    #[expect(clippy::too_many_arguments, reason = "each is a part of one control")]
    pub fn element(
        &self,
        id: &'static str,
        label: String,
        kept: f32,
        value: Value,
        description: String,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let Value { words, read_out } = value;
        let shown = self.shown(kept);
        if self.state.read(cx).value().end() != shown {
            self.state
                .update(cx, |state, cx| state.set_value(shown, window, cx));
        }
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-value")))
                            .text_sm()
                            .text_color(cx.tokens().ink_muted)
                            .child(words.clone()),
                    ),
            )
            .child(
                Slider::new(&self.state)
                    .accessibility_label(label)
                    .accessibility_value_text(read_out.unwrap_or(words))
                    .accessibility_description(description),
            )
    }
}
