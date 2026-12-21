//! A message's lines of text as part of the window's text selection (gpui-base's
//! `TextSelection`), as a browser lets a page's text be selected: a drag across messages selects
//! the text between its two ends in reading order, drawn over exactly the clusters it holds, and
//! copying gives that text.

use crate::theme::{ActiveTokens as _, Selection, selection};
use gpui_kit::base::{TextSelectionHandle, TextSelectionRegistration, TextSelectionRun};
use gpui_kit::*;
use std::ops::Range;
use std::rc::Rc;

/// A laid-out line of text, drawn by `child` (its `StyledText`, or what wraps one), that takes
/// part in the window's selection.
pub struct SelectableLine {
    id: ElementId,
    text: SharedString,
    layout: TextLayout,
    child: AnyElement,
    left_out: Rc<[Range<usize>]>,
    copied_as: Rc<[(Range<usize>, SharedString)]>,
}

impl SelectableLine {
    /// `child` draws `text`, whose layout is `layout`; `id` keeps the line's place in the
    /// selection from one frame to the next.
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        layout: TextLayout,
        child: impl IntoElement,
    ) -> Self {
        SelectableLine {
            id: id.into(),
            text: text.into(),
            layout,
            child: child.into_any_element(),
            left_out: Rc::default(),
            copied_as: Rc::default(),
        }
    }

    /// Leaves `ranges` of the text, in order and apart, out of the selection, however much around
    /// them it takes: they are not drawn selected, and a copy goes without them.
    pub fn leaving_out(mut self, ranges: Vec<Range<usize>>) -> Self {
        self.left_out = ranges.into();
        self
    }

    /// Copies each of `ranges` of the text, in order and apart, as the text beside it.
    pub fn copying_as(mut self, ranges: Vec<(Range<usize>, SharedString)>) -> Self {
        self.copied_as = ranges.into();
        self
    }

    /// The line as the window's selection takes part in it, drawn within `bounds`.
    fn run(&self, bounds: Bounds<Pixels>) -> TextSelectionRun {
        TextSelectionRun::new(self.text.clone(), self.layout.clone(), bounds)
            .leaving_out(self.left_out.clone())
            .copying_as(self.copied_as.clone())
    }
}

/// What a line keeps between frames: its part in the selection, and what redraws the window when
/// a drag changes the selection without a frame of its own.
struct Kept {
    handle: TextSelectionHandle,
    _refresh: Subscription,
}

impl Element for SelectableLine {
    type RequestLayoutState = TextSelectionHandle;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TextSelectionHandle) {
        let handle = window.with_element_state(
            id.expect("a selectable line has an id"),
            |kept: Option<Kept>, window| {
                let kept = kept.unwrap_or_else(|| {
                    let handle = TextSelectionHandle::new(self.text.clone(), cx);
                    let refresh = handle.refresh_window_on_change(window, cx);
                    Kept {
                        handle,
                        _refresh: refresh,
                    }
                });
                (kept.handle.clone(), kept)
            },
        );
        // What the line gives a copy made before it is painted with the selection it is in.
        let whole = self.run(Bounds::default()).copied(0..self.text.len());
        handle.set_fallback_copy_text(whole, cx);
        (self.child.request_layout(window, cx), handle)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut TextSelectionHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Inserted before the text's own, so its links and spoilers stay on top for a click.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        // Lines are painted in reading order, which orders them in a selection across several.
        let registration = TextSelectionRegistration::new(hitbox, bounds)
            .in_paint_order()
            .with_text_bounds(vec![bounds])
            .with_rendered_element(handle, window, cx);
        handle.register(registration, window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut TextSelectionHandle,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let copied = handle.projected_copy_text(cx);
        let run = self.run(bounds);
        let projection = handle.update_runs(std::slice::from_ref(&run), cx);
        if copied != handle.projected_copy_text(cx) {
            window.refresh();
        }
        // The text draws its selection itself, over its runs' backgrounds (code, a tag) and
        // beneath its glyphs, which it draws in the selection's ink.
        let Selection { ground, ink } = selection(cx.tokens());
        let ranges: Vec<_> = projection
            .ranges()
            .iter()
            .flatten()
            .flat_map(|range| run.selected(range.clone()))
            .collect();
        self.layout
            .set_selected((!ranges.is_empty()).then(|| SelectedText {
                ranges,
                ground: ground.into(),
                ink: ink.into(),
            }));
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    // `gpui_kit::*` names GPUI's `test` attribute, hence the standard one's full path below.
    use super::*;
    use crate::fonts::TEXT_FAMILY;
    use gpui_kit::base::{TextSelection, TextSelectionLayer};
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::test::TestEventExt as _;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    /// Lines of text, each right-aligned when it reads right to left, as a message draws them.
    struct Lines {
        texts: Vec<(&'static str, bool)>,
        layouts: Rc<RefCell<Vec<TextLayout>>>,
    }

    impl Render for Lines {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let mut layouts = self.layouts.borrow_mut();
            layouts.clear();
            div()
                .size_full()
                .font_family(TEXT_FAMILY)
                .text_size(px(16.))
                .line_height(px(24.))
                .child(TextSelectionLayer)
                .child(
                    div()
                        .w(px(LINE_WIDTH))
                        .children(self.texts.iter().enumerate().map(|(index, (text, rtl))| {
                            let styled = StyledText::new(*text);
                            layouts.push(styled.layout().clone());
                            div().w_full().when(*rtl, |line| line.text_right()).child(
                                SelectableLine::new(
                                    ElementId::NamedInteger("line".into(), index as u64),
                                    *text,
                                    styled.layout().clone(),
                                    styled,
                                ),
                            )
                        })),
                )
        }
    }

    const LINE_WIDTH: f32 = 600.;

    /// A headless app that lays text out as the client does, with its fonts and theme, and
    /// draws nothing.
    pub(crate) fn headless() -> HeadlessAppContext {
        headless_with(Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new(
            "Noto Sans",
        )))
    }

    /// [`headless`], laying text out by `text_system`.
    pub(crate) fn headless_with(text_system: Arc<dyn PlatformTextSystem>) -> HeadlessAppContext {
        let mut cx =
            HeadlessAppContext::with_platform(text_system, Arc::new(crate::icons::Assets), || {
                Ok(None)
            });
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::fonts::install(cx).unwrap();
            crate::theme::apply(
                crate::theme::Choices::default(),
                WindowAppearance::Light,
                cx,
            );
        });
        cx
    }

    /// A headless window with the client's fonts drawing `texts`, and their layouts.
    fn window(
        texts: Vec<(&'static str, bool)>,
    ) -> (
        HeadlessAppContext,
        AnyWindowHandle,
        Rc<RefCell<Vec<TextLayout>>>,
    ) {
        let mut cx = headless();
        let layouts = Rc::new(RefCell::new(Vec::new()));
        let kept = layouts.clone();
        let window = cx
            .open_window(size(px(800.), px(400.)), move |_, cx| {
                cx.new(|_| Lines {
                    texts,
                    layouts: kept,
                })
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            let _ = window.draw(cx);
        })
        .unwrap();
        (cx, window.into(), layouts)
    }

    /// Drags from `from` to `to` and returns what copying would.
    fn drag(
        cx: &mut HeadlessAppContext,
        window: AnyWindowHandle,
        from: Point<Pixels>,
        to: Point<Pixels>,
    ) -> String {
        cx.update_window(window, |_, window, cx| {
            window.pointer_down(from, MouseButton::Left, cx);
            window.pointer_move(to, Some(MouseButton::Left), cx);
            window.pointer_up(to, MouseButton::Left, cx);
            TextSelection::selected_text(window, cx)
        })
        .unwrap()
    }

    /// Where a caret at `index` of the line is drawn, halfway down its row.
    fn caret(layout: &TextLayout, index: usize) -> Point<Pixels> {
        let at = layout.position_for_index(index).unwrap();
        point(at.x, at.y + layout.line_height() / 2.)
    }

    /// A drag between two carets in bidirectional text selects the text between them in logical
    /// order, as Chromium does, not the graphemes drawn between their x: in "abc אבג def",
    /// from after "ab" to after "א" is "c א", though "ב" and "ג" are drawn between the two.
    #[::core::prelude::v1::test]
    fn a_drag_selects_the_text_between_its_carets() {
        let text = "abc אבג def";
        let (mut cx, window, layouts) = window(vec![(text, false)]);
        let layout = layouts.borrow()[0].clone();
        let alef = text.find('א').unwrap();
        let after_alef = alef + 'א'.len_utf8();
        for (from, to) in [
            (2, after_alef),
            (after_alef, 2),
            (0, text.len()),
            (alef, 12),
        ] {
            let selected = drag(&mut cx, window, caret(&layout, from), caret(&layout, to));
            assert_eq!(
                selected,
                text[from.min(to)..from.max(to)],
                "{from}..{to} of {text:?}"
            );
        }
    }

    /// A line that reads right to left is drawn at the right, and a press lands where its
    /// graphemes are drawn there, not where they would be at the left: a drag across the whole
    /// of what is drawn selects it all, and its selection is drawn over it.
    #[::core::prelude::v1::test]
    fn a_right_aligned_line_is_selected_where_it_is_drawn() {
        let text = "שלום עולם";
        let (mut cx, window, layouts) = window(vec![(text, true)]);
        let layout = layouts.borrow()[0].clone();
        let bounds = layout.bounds();
        let width = layout.line_layouts()[0].width();
        assert!(
            width < bounds.size.width / 2.,
            "the line is narrower than its box"
        );
        let middle = bounds.origin.y + layout.line_height() / 2.;
        let right = point(bounds.right() - px(0.5), middle);
        let left = point(bounds.right() - width + px(0.5), middle);
        assert_eq!(drag(&mut cx, window, right, left), text);
        let boxes = cx
            .update_window(window, |_, window, _| {
                layout.selection_bounds(0..text.len(), window)
            })
            .unwrap();
        assert!(!boxes.is_empty());
        for selected in boxes {
            assert!(
                selected.left() >= bounds.right() - width - px(0.5)
                    && selected.right() <= bounds.right() + px(0.5),
                "{selected:?} is not over the text, drawn from {:?} to {:?}",
                bounds.right() - width,
                bounds.right()
            );
        }
    }

    /// A drag from one line into the next selects the end of the first and the start of the
    /// second, in reading order, with the line break between them.
    /// The space a line breaks at takes no room in a right-aligned line: the words meet the right
    /// edge on every row, whichever way they read.
    #[::core::prelude::v1::test]
    fn a_wrapped_lines_rows_meet_the_edge_by_their_words() {
        let latin = "Every row of this sentence ends where the box it is written in ends, and none \
                     stops the width of a space short of it, however many rows it takes to say so.";
        let hebrew = "כל שורה של המשפט הזה מתחילה בקצה של התיבה שבה היא כתובה, ואף אחת מהן אינה \
                      מתחילה ברוחב של רווח ממנו, ולא משנה כמה שורות נדרשות כדי לומר זאת עד הסוף.";
        let (mut cx, window, layouts) = window(vec![(latin, true), (hebrew, true)]);
        let layouts = layouts.borrow().clone();
        for (text, layout) in [latin, hebrew].into_iter().zip(layouts) {
            let right = layout.bounds().right();
            // The furthest right a word of each row reaches.
            let mut rows: Vec<(Pixels, Pixels)> = Vec::new();
            let mut from = 0;
            for word in text.split(' ') {
                let drawn = cx
                    .update_window(window, |_, window, _| {
                        layout.selection_bounds(from..from + word.len(), window)
                    })
                    .unwrap();
                for word in drawn {
                    match rows.last_mut() {
                        Some((top, edge)) if *top == word.top() => {
                            *edge = (*edge).max(word.right())
                        }
                        _ => rows.push((word.top(), word.right())),
                    }
                }
                from += word.len() + 1;
            }
            assert!(rows.len() > 1, "{text:?} takes one row");
            for (row, (_, edge)) in rows.into_iter().enumerate() {
                assert!(
                    (right - edge).abs() < px(1.5),
                    "row {row} of {text:?} ends {:?} from the edge",
                    right - edge
                );
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_drag_across_lines_selects_in_reading_order() {
        let (mut cx, window, layouts) = window(vec![("first line", false), ("second line", false)]);
        let (first, second) = {
            let layouts = layouts.borrow();
            (layouts[0].clone(), layouts[1].clone())
        };
        let selected = drag(&mut cx, window, caret(&first, 6), caret(&second, 6));
        assert_eq!(selected, "line\nsecond");
    }
}
