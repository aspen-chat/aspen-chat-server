//! Lines over time on one scale (`LineChart.tsx`), drawn by GPUI: 2px lines, hairline gridlines
//! at round values from zero (`aspen_client_core::chart`, which `spec/chart_vectors.json` holds to
//! the TypeScript client's), and a crosshair that snaps to the nearest step under the pointer or,
//! from the keyboard, moves with the arrow keys, Home, and End, reading out every line's value
//! there and its date. A single series sits over a 10% wash of its colour with its latest value
//! labelled at the line's end, and is named by the chart's label; several are named by a legend
//! of line keys, in the order given, and in the readout. A step without a value breaks its line.
//!
//! The picture is one canvas, hidden from assistive technology: the chart is a group named by
//! its label, its readout a status a screen reader hears as it moves, and every value is in the
//! table its owner offers beside it (Show as table), as the TypeScript client's are.

use crate::spoken;
use crate::theme::ActiveTokens as _;
use aspen_client_core::chart::{
    ChartKey, Scale, labelled_steps, nearest_step, runs, stepped, x_of,
};
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// The plot's height; the x-axis band is below it, inside the chart's own height.
const PLOT_HEIGHT: f32 = 160.;
const AXIS_BAND: f32 = 24.;
const MARGIN_TOP: f32 = 12.;
const MARGIN_LEFT: f32 = 44.;
/// The room after the plot: enough for a value labelled at the line's end, or none.
const END_LABEL_SPACE: f32 = 44.;
const NO_END_LABEL_SPACE: f32 = 12.;
const LINE_WIDTH: f32 = 2.;
const MARKER_RADIUS: f32 = 4.;
/// The ring of the chart's surface around a marker, so it stands off the line beneath it.
const MARKER_RING: f32 = 2.;
const AXIS_TEXT: f32 = 11.;
const END_TEXT: f32 = 12.;

/// One line of a chart.
#[derive(Clone)]
pub struct ChartSeries {
    /// What the line is, in the legend and the readout.
    pub name: SharedString,
    pub color: Hsla,
    /// A value for each of the chart's steps; `None` where there is none, which breaks the line.
    pub values: Vec<Option<f64>>,
}

/// Writes a step's moment, given in milliseconds since the epoch.
pub type Describe = Rc<dyn Fn(i64) -> String>;
/// Writes a value as the axis and the readout say it.
pub type Say = Rc<dyn Fn(f64) -> String>;

/// A chart, drawn as the TypeScript client's `LineChart` draws one. Its crosshair is held by the
/// window under the chart's id, so it survives the redraws of the view that owns it.
#[derive(IntoElement)]
pub struct LineChart {
    id: SharedString,
    label: String,
    /// When each step began, oldest first, in milliseconds since the epoch.
    ats: Vec<i64>,
    series: Vec<ChartSeries>,
    /// A step's date as the readout says it (`Sep 27`, `Week of Sep 21`).
    describe: Describe,
    /// A date as the axis says it, shorter.
    axis_date: Describe,
    say: Say,
    /// Drawn faded, as while the next range loads.
    dimmed: bool,
}

impl LineChart {
    pub fn new(
        id: impl Into<SharedString>,
        label: String,
        ats: Vec<i64>,
        series: Vec<ChartSeries>,
        describe: Describe,
        axis_date: Describe,
    ) -> Self {
        LineChart {
            id: id.into(),
            label,
            ats,
            series,
            describe,
            axis_date,
            say: Rc::new(aspen_client_core::i18n::number),
            dimmed: false,
        }
    }

    /// Writes values with `say` rather than as plain numbers.
    pub fn values(mut self, say: Say) -> Self {
        self.say = say;
        self
    }

    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }
}

/// What a chart keeps between frames.
struct ChartState {
    focus: FocusHandle,
    /// The step under the pointer while it is over the chart.
    hovered: Option<usize>,
    /// The step the keys moved to while the chart has focus; the latest until one is pressed.
    keyed: Option<usize>,
    /// Where the chart was last drawn, which a pointer's step is measured from.
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// Where a chart's steps and values stand within it.
#[derive(Clone, Copy)]
struct Plot {
    origin: Point<Pixels>,
    width: f32,
    count: usize,
    scale_ceiling: f64,
}

impl Plot {
    fn of(bounds: Bounds<Pixels>, alone: bool, count: usize, scale: &Scale) -> Plot {
        let end = if alone {
            END_LABEL_SPACE
        } else {
            NO_END_LABEL_SPACE
        };
        Plot {
            origin: bounds.origin,
            width: (f32::from(bounds.size.width) - MARGIN_LEFT - end).max(1.),
            count,
            scale_ceiling: scale.ceiling,
        }
    }

    /// Across the chart, from its start, to where step `at` stands.
    fn x_in(&self, at: usize) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let x = x_of(at, self.count, f64::from(self.width)) as f32;
        MARGIN_LEFT + x
    }

    fn x(&self, at: usize) -> Pixels {
        self.origin.x + px(self.x_in(at))
    }

    fn y(&self, value: f64) -> Pixels {
        #[allow(clippy::cast_possible_truncation)]
        let height = (value.max(0.) / self.scale_ceiling) as f32;
        self.origin.y + px(MARGIN_TOP + PLOT_HEIGHT - height * PLOT_HEIGHT)
    }

    fn at(&self, at: usize, value: f64) -> Point<Pixels> {
        point(self.x(at), self.y(value))
    }
}

/// The one line of a single-series chart when it has a value at every step: only then is there
/// an area under it to wash and an end to label.
fn alone(series: &[ChartSeries]) -> Option<&ChartSeries> {
    match series {
        [only] if only.values.iter().all(Option::is_some) => Some(only),
        _ => None,
    }
}

fn chart_height() -> Pixels {
    px(MARGIN_TOP + PLOT_HEIGHT + AXIS_BAND)
}

/// A short stroke of a line's colour, naming it in the legend and the readout.
fn line_key(color: Hsla) -> Div {
    div()
        .flex_none()
        .w(px(12.))
        .h(px(2.))
        .rounded_full()
        .bg(color)
}

impl RenderOnce for LineChart {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tokens = cx.tokens();
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| ChartState {
            focus: cx.focus_handle().tab_stop(true),
            hovered: None,
            keyed: None,
            bounds: Rc::new(Cell::new(Bounds::default())),
        });
        let count = self.ats.len();
        let last = count.checked_sub(1);
        let focused = state.read(cx).focus.is_focused(window);
        if !focused && state.read(cx).keyed.is_some() {
            state.update(cx, |state, _| state.keyed = None);
        }
        let (focus, hovered, keyed, bounds_cell) = {
            let held = state.read(cx);
            (
                held.focus.clone(),
                held.hovered,
                held.keyed,
                held.bounds.clone(),
            )
        };
        let active = hovered
            .or(if focused { keyed.or(last) } else { None })
            .filter(|at| *at < count);
        let scale = Scale::fitting(self.series.iter().map(|series| series.values.as_slice()));
        let lone = alone(&self.series).is_some();
        let several = self.series.len() > 1;

        let legend = several.then(|| {
            h_flex()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .mb_1()
                .text_xs()
                .text_color(tokens.ink_muted)
                .children(self.series.iter().map(|series| {
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(line_key(series.color))
                        .child(series.name.clone())
                }))
        });

        // The readout, beside the crosshair on whichever side has the room, so it never covers
        // the values it reads out.
        let readout =
            active.map(|at| {
                let drawn = bounds_cell.get();
                let plot = Plot::of(
                    Bounds {
                        origin: Point::default(),
                        size: drawn.size,
                    },
                    lone,
                    count,
                    &scale,
                );
                let x = plot.x_in(at);
                let width = f32::from(drawn.size.width);
                let lines: Vec<(Option<Hsla>, String, Option<SharedString>)> = self
                    .series
                    .iter()
                    .map(|series| {
                        let value = series
                            .values
                            .get(at)
                            .copied()
                            .flatten()
                            .map_or_else(|| "—".to_owned(), |value| (self.say)(value));
                        (
                            several.then_some(series.color),
                            value,
                            several.then(|| series.name.clone()),
                        )
                    })
                    .collect();
                let when = (self.describe)(self.ats[at]);
                let spoken: Vec<String> = lines
                    .iter()
                    .map(|(_, value, name)| match name {
                        Some(name) => format!("{name} {value}"),
                        None => value.clone(),
                    })
                    .chain(std::iter::once(when.clone()))
                    .collect();
                div()
                    .id(SharedString::from(format!("{}-readout", self.id)))
                    .test_support()
                    .role(Role::Status)
                    .aria_label(spoken.join(", "))
                    .absolute()
                    .top_0()
                    .map(|readout| {
                        if x > width / 2. {
                            readout.right(px(width - x + 12.))
                        } else {
                            readout.left(px(x + 12.))
                        }
                    })
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(tokens.line)
                    .bg(tokens.surface_raised)
                    .shadow_md()
                    .whitespace_nowrap()
                    .children(lines.into_iter().map(|(color, value, name)| {
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .text_sm()
                            .children(color.map(line_key))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(value))
                            .children(name.map(|name| {
                                div().text_xs().text_color(tokens.ink_muted).child(name)
                            }))
                    }))
                    .child(div().text_xs().text_color(tokens.ink_muted).child(when))
            });

        let picture = {
            let series = self.series.clone();
            let ats = self.ats.clone();
            let axis_date = self.axis_date.clone();
            let say = self.say.clone();
            let scale = scale.clone();
            let bounds_cell = bounds_cell.clone();
            canvas(
                move |bounds, _, _| bounds_cell.set(bounds),
                move |bounds, _, window, cx| {
                    paint(
                        &Painting {
                            series: &series,
                            ats: &ats,
                            axis_date: &axis_date,
                            say: &say,
                            scale: &scale,
                            active,
                        },
                        bounds,
                        window,
                        cx,
                    );
                },
            )
            .size_full()
        };

        let hover_state = state.clone();
        let read_state = state.clone();
        let read_at = Rc::new(move |at: Point<Pixels>, cx: &mut App| {
            read_state.update(cx, |state, cx| {
                let drawn = state.bounds.get();
                let plot = Plot::of(drawn, lone, count, &scale);
                let offset = f32::from(at.x - drawn.origin.x) - MARGIN_LEFT;
                let at = nearest_step(f64::from(offset), f64::from(plot.width), count);
                if state.hovered != at {
                    state.hovered = at;
                    cx.notify();
                }
            });
        });
        let read_pressed = read_at.clone();
        let key_state = state.clone();
        let frame = div()
            .id(self.id.clone())
            .test_support()
            .track_focus(&focus)
            .role(Role::Group)
            .aria_label(self.label.clone())
            .relative()
            .w_full()
            .h(chart_height())
            .rounded_md()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|frame| frame.border_color(tokens.accent))
            .on_hover(move |inside, _, cx| {
                if !inside {
                    hover_state.update(cx, |state, cx| {
                        state.hovered = None;
                        cx.notify();
                    });
                }
            })
            .on_mouse_move(move |event: &MouseMoveEvent, _, cx| read_at(event.position, cx))
            // A finger hovers nothing: its tap reads the values where it lands.
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                read_pressed(event.position, cx)
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = match event.keystroke.key.as_str() {
                    "left" => ChartKey::Left,
                    "right" => ChartKey::Right,
                    "home" => ChartKey::Home,
                    "end" => ChartKey::End,
                    _ => return,
                };
                key_state.update(cx, |state, cx| {
                    let from = if state.focus.is_focused(window) {
                        state.keyed.or(last)
                    } else {
                        None
                    };
                    state.keyed = stepped(from, key, count);
                    cx.notify();
                });
                cx.stop_propagation();
            })
            .child(picture)
            .children(readout);

        div()
            .w_full()
            .when(self.dimmed, |chart| chart.opacity(0.5))
            .children(legend)
            .child(frame)
    }
}

/// What a chart's picture is drawn from.
struct Painting<'a> {
    series: &'a [ChartSeries],
    ats: &'a [i64],
    axis_date: &'a Describe,
    say: &'a Say,
    scale: &'a Scale,
    active: Option<usize>,
}

/// The font a chart's figures are written in: the window's, with figures of one width so the
/// axis's values line up.
fn figures_font(window: &Window, weight: FontWeight) -> Font {
    let mut font = window.text_style().font();
    font.weight = weight;
    font.features = FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)]));
    font
}

/// Where a label stands against the point it names.
#[derive(Clone, Copy)]
enum Anchor {
    Start,
    Middle,
    End,
}

/// Writes `text` at `size` with its line's middle at `y`, its `anchor` at `x`.
#[allow(clippy::too_many_arguments)]
fn label(
    text: String,
    x: Pixels,
    y: Pixels,
    anchor: Anchor,
    size: f32,
    color: Hsla,
    weight: FontWeight,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: text.len(),
        font: figures_font(window, weight),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
        spacing: RunSpacing::default(),
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(size), &[run], None);
    let width = line.width();
    let left = match anchor {
        Anchor::Start => x,
        Anchor::Middle => x - width / 2.,
        Anchor::End => x - width,
    };
    let height = px(size * 1.4);
    let _ = line.paint(
        point(left, y - height / 2.),
        height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

fn dot(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    let size = px(radius * 2.);
    window.paint_quad(
        fill(
            Bounds {
                origin: point(center.x - px(radius), center.y - px(radius)),
                size: Size {
                    width: size,
                    height: size,
                },
            },
            color,
        )
        .corner_radii(px(radius)),
    );
}

/// A marker on a line: a dot of its colour in a ring of the chart's surface.
fn marker(center: Point<Pixels>, color: Hsla, ring: Hsla, window: &mut Window) {
    dot(center, MARKER_RADIUS + MARKER_RING, ring, window);
    dot(center, MARKER_RADIUS, color, window);
}

fn stroke_style() -> PathStyle {
    PathStyle::Stroke(StrokeOptions {
        line_width: LINE_WIDTH,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..StrokeOptions::default()
    })
}

fn paint(painting: &Painting, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let tokens = cx.tokens();
    let ink_muted: Hsla = tokens.ink_muted.into();
    let count = painting.ats.len();
    let lone = alone(painting.series);
    let plot = Plot::of(bounds, lone.is_some(), count, painting.scale);
    let left = bounds.origin.x + px(MARGIN_LEFT);
    let right = left + px(plot.width);
    let foot = plot.y(0.);

    for tick in painting.scale.ticks() {
        let y = plot.y(tick).round();
        window.paint_quad(fill(
            Bounds {
                origin: point(left, y),
                size: Size {
                    width: right - left,
                    height: px(1.),
                },
            },
            tokens.line,
        ));
        label(
            (painting.say)(tick),
            left - px(8.),
            y,
            Anchor::End,
            AXIS_TEXT,
            ink_muted,
            FontWeight::NORMAL,
            window,
            cx,
        );
    }
    let Some(last) = count.checked_sub(1) else {
        return;
    };
    for at in labelled_steps(count, f64::from(plot.width)) {
        let anchor = if at == 0 {
            Anchor::Start
        } else if at == last {
            Anchor::End
        } else {
            Anchor::Middle
        };
        label(
            (painting.axis_date)(painting.ats[at]),
            plot.x(at),
            foot + px(AXIS_BAND / 2. + 2.),
            anchor,
            AXIS_TEXT,
            ink_muted,
            FontWeight::NORMAL,
            window,
            cx,
        );
    }

    if let Some(only) = lone {
        let mut wash = PathBuilder::fill();
        for (at, value) in only.values.iter().enumerate() {
            let value = value.unwrap_or_default();
            if at == 0 {
                wash.move_to(plot.at(at, value));
            } else {
                wash.line_to(plot.at(at, value));
            }
        }
        wash.line_to(point(plot.x(last), foot));
        wash.line_to(point(plot.x(0), foot));
        wash.close();
        if let Ok(path) = wash.build() {
            window.paint_path(path, only.color.opacity(0.1));
        }
    }

    for series in painting.series {
        for run in runs(&series.values) {
            if let [(at, value)] = run.as_slice() {
                // A value with none on either side is a line of no length, drawn as a dot as
                // wide as the line.
                dot(plot.at(*at, *value), LINE_WIDTH / 2., series.color, window);
                continue;
            }
            let mut line = PathBuilder::default().with_style(stroke_style());
            for (place, (at, value)) in run.iter().enumerate() {
                if place == 0 {
                    line.move_to(plot.at(*at, *value));
                } else {
                    line.line_to(plot.at(*at, *value));
                }
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, series.color);
            }
        }
    }

    let surface: Hsla = tokens.surface_raised.into();
    if let Some(only) = lone
        && let Some(Some(value)) = only.values.last()
    {
        let end = plot.at(last, *value);
        marker(end, only.color, surface, window);
        label(
            (painting.say)(*value),
            end.x + px(8.),
            end.y,
            Anchor::Start,
            END_TEXT,
            tokens.ink.into(),
            FontWeight::SEMIBOLD,
            window,
            cx,
        );
    }

    if let Some(at) = painting.active {
        let x = plot.x(at).round();
        window.paint_quad(fill(
            Bounds {
                origin: point(x, bounds.origin.y + px(MARGIN_TOP)),
                size: Size {
                    width: px(1.),
                    height: px(PLOT_HEIGHT),
                },
            },
            ink_muted,
        ));
        for series in painting.series {
            if let Some(Some(value)) = series.values.get(at) {
                marker(plot.at(at, *value), series.color, surface, window);
            }
        }
    }
}

/// The heading of a chart's figure: what it charts, and a line under it.
pub fn caption(id: &str, title: String, hint: Option<String>, cx: &App) -> Div {
    let tokens = cx.tokens();
    div()
        .child(
            spoken::said(SharedString::from(format!("{id}-title")), title)
                .text_sm()
                .font_weight(FontWeight::MEDIUM),
        )
        .children(hint.map(|hint| {
            spoken::said(SharedString::from(format!("{id}-hint")), hint)
                .text_xs()
                .text_color(tokens.ink_muted)
        }))
}

#[cfg(test)]
mod tests {
    use super::{ChartSeries, LineChart};
    use crate::theme::{self, Choices};
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        Context, InputEvent as _, IntoElement, ParentElement as _, Pixels, Point, Render,
        Styled as _, TestAppContext, TouchEvent, TouchId, TouchPhase, VisualTestContext, Window,
        WindowAppearance, black, div, point, px,
    };
    use std::rc::Rc;

    /// Five steps, the first 0, the last 4.
    struct Charted;

    impl Render for Charted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let series = ChartSeries {
                name: "Members".into(),
                color: black(),
                values: (0..5).map(|value| Some(f64::from(value))).collect(),
            };
            let step = |at: i64| format!("step {at}");
            div().w(px(400.)).child(LineChart::new(
                "chart",
                "Members".to_owned(),
                (0..5).collect(),
                vec![series],
                Rc::new(step),
                Rc::new(step),
            ))
        }
    }

    /// Draws the window and answers whether the readout says `values`.
    fn says(values: &str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            !window.find_all_by_label(values).is_empty()
        })
    }

    /// A finger hovers nothing, so its tap reads the values of the step it lands on, and the next
    /// tap another's.
    #[gpui_kit::test]
    fn a_tap_reads_the_values_where_it_lands(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            theme::apply(Choices::default(), WindowAppearance::Light, cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Charted);
        assert!(!says("0, step 0", cx));
        let chart = cx.update(|window, _| window.find("chart").bounds());
        let tap = |at: Point<Pixels>, cx: &mut VisualTestContext| {
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                cx.update(|window, cx| {
                    let touch = TouchEvent {
                        id: TouchId(1),
                        phase,
                        position: at,
                        predicted_position: None,
                        force: None,
                    };
                    window.dispatch_event(touch.to_platform_input(), cx);
                });
            }
        };
        tap(point(chart.left() + px(45.), chart.center().y), cx);
        assert!(says("0, step 0", cx));
        tap(chart.center(), cx);
        assert!(says("2, step 2", cx));
    }
}
