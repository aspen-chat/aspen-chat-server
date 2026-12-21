//! The Overview tab (`Overview.tsx`, `Growth.tsx`): the deployment's totals as a row of figures,
//! and how many users and communities it has had over a range, as two charts sharing one row of
//! range buttons. Two charts rather than one with two scales: a chart of two scales invents a
//! relation between its lines, and on one scale the smaller series would lie flat.

use super::parts::{
    Cell, Head, Read, TableShape, Width, choice_row, panel, read_failed, section, table,
    table_toggle,
};
use crate::chart::{ChartSeries, LineChart};
use crate::settings_search::{Setting, anchor};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{AdminOverview, Growth, GrowthUnit};
use aspen_client_core::admin::{AdminTab, GrowthRange};
use aspen_client_core::i18n::{figures, tr};
use aspen_client_core::sync::Sync;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// Opens another of the dashboard's tabs, as a figure's label links to the tab listing what it
/// counts.
pub type Choose = Rc<dyn Fn(AdminTab, &mut Window, &mut App)>;

fn range_name(range: GrowthRange) -> String {
    match range {
        GrowthRange::ThreeMonths => tr::admin::ranges::three_months(),
        GrowthRange::SixMonths => tr::admin::ranges::six_months(),
        GrowthRange::OneYear => tr::admin::ranges::one_year(),
        GrowthRange::FiveYears => tr::admin::ranges::five_years(),
        GrowthRange::AllTime => tr::admin::ranges::all_time(),
    }
}

/// How a step of `unit` is named in the readout and the table (`describer`): in UTC, since a
/// point is the start of a day, a week, or a month of UTC's calendar, which in the viewer's zone
/// would be the evening before anywhere west of it.
fn describe(unit: GrowthUnit) -> Rc<dyn Fn(i64) -> String> {
    Rc::new(move |at| match unit {
        GrowthUnit::Week => tr::admin::week_of(figures::utc_month_day(at)),
        GrowthUnit::Month => figures::utc_month(at),
        GrowthUnit::Day | GrowthUnit::Unrecognized => figures::utc_month_day(at),
    })
}

/// How a step of `unit` is named along the axis, shorter (`axisDate`).
fn axis_date(unit: GrowthUnit) -> Rc<dyn Fn(i64) -> String> {
    Rc::new(move |at| match unit {
        GrowthUnit::Month => figures::utc_short_month(at),
        GrowthUnit::Day | GrowthUnit::Week | GrowthUnit::Unrecognized => figures::utc_month_day(at),
    })
}

/// What a growth chart counts.
#[derive(Clone, Copy, PartialEq)]
enum Counted {
    Users,
    Communities,
}

impl Counted {
    fn name(self) -> String {
        match self {
            Counted::Users => tr::admin::users(),
            Counted::Communities => tr::admin::communities(),
        }
    }

    fn tab(self) -> AdminTab {
        match self {
            Counted::Users => AdminTab::Users,
            Counted::Communities => AdminTab::Communities,
        }
    }

    fn of(self, point: &aspen_client_api::GrowthPoint) -> i64 {
        match self {
            Counted::Users => point.users,
            Counted::Communities => point.communities,
        }
    }
}

pub struct Overview {
    sync: Sync,
    choose: Choose,
    totals: Read<AdminOverview>,
    range: GrowthRange,
    /// The last growth read and the range it was of, kept drawn, faded, while another loads.
    growth: Read<(GrowthRange, Growth)>,
    as_table: bool,
}

fn totals_of(view: &mut Overview) -> &mut Read<AdminOverview> {
    &mut view.totals
}

fn growth_of(view: &mut Overview) -> &mut Read<(GrowthRange, Growth)> {
    &mut view.growth
}

impl Overview {
    pub fn new(sync: Sync, choose: Choose, cx: &mut Context<Self>) -> Self {
        let mut view = Overview {
            sync,
            choose,
            totals: Read::default(),
            range: GrowthRange::ThreeMonths,
            growth: Read::default(),
            as_table: false,
        };
        view.read_totals(cx);
        view.read_growth(cx);
        view
    }

    fn read_totals(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = {
            let sync = sync.clone();
            async move { sync.admin_overview().await }
        };
        self.totals.start(cx, &sync, totals_of, load);
    }

    fn read_growth(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let range = self.range;
        let load = {
            let sync = sync.clone();
            async move { Ok((range, sync.admin_growth(range).await?)) }
        };
        self.growth.start(cx, &sync, growth_of, load);
    }

    fn choose_range(&mut self, range: GrowthRange, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.read_growth(cx);
            cx.notify();
        }
    }

    /// A headline figure: its label (a link to the tab listing what it counts, where there is
    /// one), its value or a skeleton its size while it is on its way, and a line under it.
    #[allow(clippy::too_many_arguments)]
    fn figure(
        &self,
        id: &str,
        label: String,
        tab: Option<AdminTab>,
        value: Option<String>,
        detail: Option<String>,
        small: bool,
        cx: &App,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let failed = self.totals.error.is_some();
        let value = value.or_else(|| failed.then(|| "—".to_owned()));
        let said = [Some(label.clone()), value.clone(), detail.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        let label_element = match tab {
            Some(tab) => {
                let choose = self.choose.clone();
                div()
                    .id(SharedString::from(format!("{id}-link")))
                    .test_support()
                    .role(Role::Link)
                    .aria_label(label.clone())
                    .cursor_pointer()
                    .tab_index(0)
                    .hover(|link| link.text_color(tokens.ink))
                    .focus_visible(|link| link.underline())
                    .on_click(move |_, window, cx| choose(tab, window, cx))
                    .child(label)
                    .into_any_element()
            }
            None => div().child(label).into_any_element(),
        };
        v_flex()
            .id(SharedString::from(id.to_owned()))
            .test_support()
            .role(Role::Group)
            .aria_label(said)
            .when(value.is_none(), |card| card.aria_busy(true))
            .flex_1()
            .min_w(px(180.))
            .gap_1()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(tokens.line)
            .bg(tokens.surface_raised)
            .child(
                div()
                    .text_sm()
                    .text_color(tokens.ink_muted)
                    .child(label_element),
            )
            .child(match value {
                Some(value) => div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|value| {
                        if small {
                            value.text_xl()
                        } else {
                            value.text_3xl()
                        }
                    })
                    .child(value)
                    .into_any_element(),
                None => waiting::skeleton()
                    .h(px(if small { 28. } else { 36. }))
                    .w(px(if small { 112. } else { 64. }))
                    .into_any_element(),
            })
            .children(
                detail.map(|detail| div().text_sm().text_color(tokens.ink_muted).child(detail)),
            )
            .into_any_element()
    }

    fn totals_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let data = self.totals.data.as_ref();
        let failure = self.totals.error.clone().map(|error| {
            let view = cx.entity().downgrade();
            read_failed(
                "admin-overview",
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.read_totals(cx));
                },
                cx,
            )
        });
        let registration = data.map(|totals| {
            if totals.registration_invite_required {
                tr::admin::invite_only()
            } else {
                tr::admin::open_registration()
            }
        });
        section("admin-overview", tr::admin::overview(), None, cx)
            .children(failure)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_stretch()
                    .gap_3()
                    .child(self.figure(
                        "admin-figure-users",
                        tr::admin::users(),
                        Some(AdminTab::Users),
                        data.map(|totals| figures::headline(totals.users)),
                        data.map(|totals| {
                            tr::admin::new_this_week(figures::headline(totals.new_users_this_week))
                        }),
                        false,
                        cx,
                    ))
                    .child(self.figure(
                        "admin-figure-communities",
                        tr::admin::communities(),
                        Some(AdminTab::Communities),
                        data.map(|totals| figures::headline(totals.communities)),
                        None,
                        false,
                        cx,
                    ))
                    .child(self.figure(
                        "admin-figure-registration",
                        tr::admin::registration(),
                        None,
                        registration,
                        Some(tr::admin::registration_hint()),
                        true,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn chart(
        &self,
        counted: Counted,
        range: GrowthRange,
        growth: &Growth,
        cx: &App,
    ) -> Stateful<Div> {
        let tokens = cx.tokens();
        let id = match counted {
            Counted::Users => "admin-growth-users",
            Counted::Communities => "admin-growth-communities",
        };
        let choose = self.choose.clone();
        let title = counted.name();
        #[allow(clippy::cast_precision_loss)]
        let values = growth
            .points
            .iter()
            .map(|point| Some(counted.of(point) as f64))
            .collect();
        let chart = LineChart::new(
            SharedString::from(format!("{id}-chart")),
            tr::admin::chart_label(&title, range_name(range)),
            growth
                .points
                .iter()
                .map(|point| point.at.timestamp_millis())
                .collect(),
            vec![ChartSeries {
                name: title.clone().into(),
                color: tokens.accent.into(),
                values,
            }],
            describe(growth.unit),
            axis_date(growth.unit),
        )
        .dimmed(range != self.range);
        panel(id, cx)
            .child(
                div()
                    .id(SharedString::from(format!("{id}-link")))
                    .test_support()
                    .role(Role::Link)
                    .aria_label(title.clone())
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .tab_index(0)
                    .hover(|link| link.text_color(tokens.accent).underline())
                    .focus_visible(|link| link.underline())
                    .on_click(move |_, window, cx| choose(counted.tab(), window, cx))
                    .child(title),
            )
            .child(chart)
    }

    fn growth_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let ranges = choice_row(
            "admin-growth-range",
            tr::admin::growth_range(),
            GrowthRange::ALL
                .into_iter()
                .map(|range| (range, range_name(range)))
                .collect(),
            self.range,
            {
                let view = view.clone();
                move |range, _, cx| {
                    let _ = view.update(cx, |view, cx| view.choose_range(range, cx));
                }
            },
            cx,
        );
        let toggle = table_toggle(
            "admin-growth",
            self.as_table,
            {
                let view = view.clone();
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.as_table = !view.as_table;
                        cx.notify();
                    });
                }
            },
            cx,
        );
        let failure = self.growth.error.clone().map(|error| {
            let view = view.clone();
            read_failed(
                "admin-growth",
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.read_growth(cx));
                },
                cx,
            )
        });
        let body = match &self.growth.data {
            None if self.growth.error.is_none() => Some(
                waiting::loading("admin-growth-loading")
                    .flex_row()
                    .flex_wrap()
                    .gap_3()
                    .children((0..2).map(|at| {
                        panel(SharedString::from(format!("admin-growth-loading-{at}")), cx)
                            .child(waiting::skeleton().h(px(16.)).w(px(96.)))
                            .child(waiting::skeleton().h(px(192.)).w_full())
                    }))
                    .into_any_element(),
            ),
            None => None,
            Some((range, growth)) if self.as_table => {
                let unit = growth.unit;
                let say = describe(unit);
                let rows = growth
                    .points
                    .iter()
                    .rev()
                    .map(|point| {
                        (
                            ElementId::from(SharedString::from(point.at.to_rfc3339())),
                            vec![
                                Cell::text(say(point.at.timestamp_millis())),
                                Cell::text(figures::count(point.users)),
                                Cell::text(figures::count(point.communities)),
                            ],
                        )
                    })
                    .collect();
                Some(table(
                    TableShape {
                        id: "admin-growth-table".into(),
                        label: tr::admin::growth(),
                        heads: vec![
                            Head::text(tr::admin::when(), Width::Share(2.)),
                            Head::text(tr::admin::users(), Width::Share(1.)).numeric(),
                            Head::text(tr::admin::communities(), Width::Share(1.)).numeric(),
                        ],
                        dimmed: *range != self.range,
                        skeleton_rows: 0,
                    },
                    rows,
                    cx,
                ))
            }
            Some((range, growth)) => Some(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(self.chart(Counted::Users, *range, growth, cx))
                    .child(self.chart(Counted::Communities, *range, growth, cx))
                    .into_any_element(),
            ),
        };
        section("admin-growth", tr::admin::growth(), None, cx)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(ranges)
                    .child(div().flex_1())
                    .child(toggle),
            )
            .children(failure)
            .children(body)
            .into_any_element()
    }
}

impl Render for Overview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(self.totals_section(cx))
            .child(anchor(Setting::AdminGrowth, self.growth_section(cx), cx))
    }
}
