//! The Server fleet tab: the registered voice servers, for holders of Manage voice servers, and
//! the fleet's health (`FleetHealth.tsx`, `DatabaseLatency.tsx`), for holders of View dashboard:
//! every API server that has sent a heartbeat in the last half minute, every registered voice
//! server with its last report, every voice server reporting under an id that is not registered
//! (whose reports are ignored), how long the database has taken, and the memory NATS keeps the
//! deployment's streams in.

use super::held;
use super::parts::{
    Cell, Head, Read, TableShape, Width, caution, choice_row, every, note, panel, read_failed,
    section, status, subheading, table, table_toggle,
};
use super::voice_servers::VoiceServers;
use crate::chart::{ChartSeries, LineChart, caption};
use crate::copy_id::{self, CopyIdButton, IdThing};
use crate::icons::Icon;
use crate::settings_search::{Setting, anchor};
use crate::theme::ActiveTokens as _;
use crate::waiting;
use aspen_client_api::{
    ApiServerHealth, DatabaseLatency, DatabaseLatencyPoint, Fleet as FleetRead, LatencyFigures,
    NatsMemory, NatsMemoryScope, NatsStreamMemory, VoiceServerHealth,
};
use aspen_client_core::admin::{LatencyRange, nearly_full};
use aspen_client_core::i18n::{self, figures, tr};
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::deployment::DeploymentPermission;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;
use std::time::Duration;

/// How often the fleet is read again while it shows, as the servers report.
const FLEET_REFRESH: Duration = Duration::from_secs(10);

/// How often the latency is read again while it shows, as the servers write it.
const LATENCY_REFRESH: Duration = Duration::from_secs(60);

/// The tab: each part shown to those holding the permission it needs, read as each render
/// draws, so a permission lost or gained while the tab is open hides or shows its part.
pub struct Fleet {
    sync: Sync,
    voice_servers: Entity<VoiceServers>,
    health: Entity<FleetHealth>,
}

impl Fleet {
    pub fn new(sync: Sync, io: Io, window: &Window, cx: &mut Context<Self>) -> Self {
        let voice_servers = cx.new(|cx| VoiceServers::new(sync.clone(), cx));
        let health = cx.new(|cx| FleetHealth::new(sync.clone(), io, window, cx));
        Fleet {
            sync,
            voice_servers,
            health,
        }
    }
}

impl Render for Fleet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let held = held(&self.sync);
        v_flex()
            .gap_8()
            .when(
                held.contains(&DeploymentPermission::ManageVoiceServers),
                |tab| {
                    tab.child(anchor(
                        Setting::AdminVoiceServers,
                        self.voice_servers.clone(),
                        cx,
                    ))
                },
            )
            .when(held.contains(&DeploymentPermission::ViewDashboard), |tab| {
                tab.child(anchor(Setting::AdminFleetHealth, self.health.clone(), cx))
            })
    }
}

pub struct FleetHealth {
    sync: Sync,
    read: Read<FleetRead>,
    latency: Entity<Latency>,
    _every: Task<()>,
}

fn fleet_of(view: &mut FleetHealth) -> &mut Read<FleetRead> {
    &mut view.read
}

impl FleetHealth {
    fn new(sync: Sync, io: Io, window: &Window, cx: &mut Context<Self>) -> Self {
        let latency = cx.new(|cx| Latency::new(sync.clone(), io, window, cx));
        let mut view = FleetHealth {
            sync,
            read: Read::default(),
            latency,
            _every: every(window, cx, FLEET_REFRESH, FleetHealth::reload),
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let load = {
            let sync = sync.clone();
            async move { sync.admin_fleet().await }
        };
        self.read.start(cx, &sync, fleet_of, load);
    }

    fn api_servers(&self, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let now = self.read.at_ms;
        let servers = self.read.data.as_ref().map(|fleet| &fleet.api_servers);
        if servers.is_some_and(Vec::is_empty) {
            return note("admin-api-servers-none", tr::admin::no_api_servers(), cx);
        }
        let row = |server: &ApiServerHealth| {
            let (label, mark) = if server.server_errors_per_minute > 0. {
                (
                    tr::admin::failing(),
                    status(Icon::XCircle, tokens.danger, tr::admin::failing()),
                )
            } else {
                (
                    tr::admin::healthy(),
                    status(Icon::CheckCircle, tokens.online, tr::admin::healthy()),
                )
            };
            (
                ElementId::from(SharedString::from(server.instance.clone())),
                vec![
                    named(&server.host, &server.version, cx),
                    Cell::labelled(mark, label),
                    Cell::text(figures::since(server.started_at.timestamp_millis(), now)),
                    Cell::text(figures::count(server.event_streams)),
                    Cell::text(figures::rate(server.requests_per_minute)),
                    Cell::text(figures::rate(server.server_errors_per_minute)),
                    Cell::text(server.resident_bytes.map_or_else(
                        || "—".to_owned(),
                        |resident| figures::bytes(u64::try_from(resident).unwrap_or(0)),
                    )),
                    Cell::text(tr::admin::db_connections(
                        figures::count(i64::from(
                            server.db_connections - server.db_connections_idle,
                        )),
                        figures::count(i64::from(server.db_connections)),
                    )),
                ],
            )
        };
        table(
            TableShape {
                id: "admin-api-servers".into(),
                label: tr::admin::api_servers(),
                heads: vec![
                    Head::text(tr::admin::host(), Width::Share(1.)),
                    Head::text(tr::admin::status(), Width::Fixed(120.)),
                    Head::text(tr::admin::uptime(), Width::Fixed(96.)),
                    Head::text(tr::admin::streams(), Width::Fixed(88.)).numeric(),
                    Head::text(tr::admin::requests(), Width::Fixed(100.)).numeric(),
                    Head::text(tr::admin::errors(), Width::Fixed(80.)).numeric(),
                    Head::text(tr::admin::memory(), Width::Fixed(100.)).numeric(),
                    Head::text(tr::admin::database(), Width::Fixed(128.)),
                ],
                dimmed: false,
                skeleton_rows: self.skeleton_rows(),
            },
            servers.into_iter().flatten().map(row).collect(),
            cx,
        )
    }

    /// Two rows of skeleton while the first read is on its way.
    fn skeleton_rows(&self) -> usize {
        if self.read.data.is_none() && self.read.error.is_none() {
            2
        } else {
            0
        }
    }

    fn voice_servers(&self, show_ids: bool, cx: &App) -> AnyElement {
        let tokens = cx.tokens();
        let now = self.read.at_ms;
        let servers = self.read.data.as_ref().map(|fleet| &fleet.voice_servers);
        if servers.is_some_and(Vec::is_empty) {
            return note("admin-voice-health-none", tr::admin::no_voice_servers(), cx);
        }
        let row = |server: &VoiceServerHealth| {
            let (label, mark) = if !server.enabled {
                let label = tr::admin::disabled();
                (
                    label.clone(),
                    status(Icon::Prohibit, tokens.ink_muted, label),
                )
            } else if server.reporting {
                let label = tr::admin::reporting();
                (
                    label.clone(),
                    status(Icon::CheckCircle, tokens.online, label),
                )
            } else {
                let label = tr::admin::silent();
                (label.clone(), status(Icon::Warning, tokens.away, label))
            };
            let mut cells = vec![
                named(&server.name, &server.url, cx),
                Cell::labelled(mark, label),
                Cell::text(tr::admin::load_of(
                    figures::count(i64::from(server.participants)),
                    figures::count(i64::from(server.capacity)),
                )),
                Cell::text(server.last_report_at.map_or_else(tr::admin::never, |at| {
                    figures::ago(at.timestamp_millis(), now)
                })),
            ];
            if show_ids {
                cells.push(Cell::element(CopyIdButton::new(
                    SharedString::from(format!("admin-voice-health-id-{}", server.id)),
                    server.id.0,
                    IdThing::VoiceServer,
                )));
            }
            (
                ElementId::from(SharedString::from(server.id.to_string())),
                cells,
            )
        };
        let mut heads = vec![
            Head::text(tr::admin::name(), Width::Share(1.)),
            Head::text(tr::admin::status(), Width::Fixed(120.)),
            Head::text(tr::admin::load(), Width::Fixed(120.)).numeric(),
            Head::text(tr::admin::last_report(), Width::Fixed(140.)),
        ];
        if show_ids {
            heads.push(Head::text(tr::bots::id_column(), Width::Fixed(64.)));
        }
        table(
            TableShape {
                id: "admin-voice-health".into(),
                label: tr::admin::voice_servers(),
                heads,
                dimmed: false,
                skeleton_rows: self.skeleton_rows(),
            },
            servers.into_iter().flatten().map(row).collect(),
            cx,
        )
    }

    fn unregistered(&self, cx: &App) -> Option<AnyElement> {
        let tokens = cx.tokens();
        let now = self.read.at_ms;
        let servers = &self.read.data.as_ref()?.unregistered_voice_servers;
        if servers.is_empty() {
            return None;
        }
        let items = servers.iter().map(|server| {
            let said = tr::admin::unregistered_voice_server(
                server.id.0,
                figures::ago(server.reported_at.timestamp_millis(), now),
            );
            let fix = tr::admin::unregistered_voice_server_fix();
            h_flex()
                .id(SharedString::from(format!(
                    "admin-unregistered-{}",
                    server.id
                )))
                .test_support()
                .role(Role::ListItem)
                .aria_label(format!("{said} {fix}"))
                .items_start()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(tokens.line)
                .bg(tokens.surface_raised)
                .text_sm()
                .child(
                    gpui_kit::component::Icon::new(
                        Icon::Warning.weight(crate::icons::Weight::Fill),
                    )
                    .size(px(16.))
                    .text_color(tokens.away)
                    .flex_none()
                    .mt_0p5(),
                )
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(div().child(said))
                        .child(div().text_color(tokens.ink_muted).child(fix)),
                )
        });
        Some(
            v_flex()
                .gap_3()
                .child(subheading(
                    "admin-unregistered-heading",
                    tr::admin::unregistered_voice_servers(),
                    cx,
                ))
                .child(
                    v_flex()
                        .id("admin-unregistered")
                        .role(Role::List)
                        .aria_label(tr::admin::unregistered_voice_servers())
                        .gap_2()
                        .children(items),
                )
                .into_any_element(),
        )
    }

    fn nats(&self, cx: &App) -> Option<AnyElement> {
        let fleet = self.read.data.as_ref()?;
        // A deployment that predates the figures gives none; one whose NATS is away, `null`.
        let body = match fleet.nats_memory.as_ref()? {
            None => note("admin-nats-unread", tr::admin::nats_memory_unread(), cx),
            Some(memory) => nats_figures(memory, self.read.at_ms, cx),
        };
        Some(
            v_flex()
                .gap_3()
                .child(subheading(
                    "admin-nats-heading",
                    tr::admin::nats_memory(),
                    cx,
                ))
                .child(body)
                .into_any_element(),
        )
    }
}

/// A server's name over a line about it, read as both.
fn named(name: &str, detail: &str, cx: &App) -> Cell {
    Cell::labelled(
        v_flex()
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(name.to_owned()))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.tokens().ink_muted)
                    .child(detail.to_owned()),
            ),
        format!("{name}, {detail}"),
    )
}

fn nats_figures(memory: &NatsMemory, now: i64, cx: &App) -> AnyElement {
    let tokens = cx.tokens();
    let size = |bytes: i64| figures::bytes(u64::try_from(bytes).unwrap_or(0));
    let (reserved, used) = (size(memory.reserved_bytes), size(memory.used_bytes));
    let summary = match (memory.limit_bytes, memory.scope) {
        (None, _) => tr::admin::nats_memory_no_limit(reserved, used),
        (Some(limit), NatsMemoryScope::Server) => {
            tr::admin::nats_memory_of_server(reserved, size(limit), used)
        }
        // A scope this build does not know is told as the narrower, an account's.
        (Some(limit), NatsMemoryScope::Account | NatsMemoryScope::Unrecognized) => {
            tr::admin::nats_memory_of_account(reserved, size(limit), used)
        }
    };
    let events = memory.event_stream.as_ref();
    let full = events.is_some_and(|events| nearly_full(events.bytes, events.max_bytes));
    let rows = vec![
        stream_row(
            "admin-nats-events",
            tr::admin::nats_event_stream(),
            tr::admin::nats_event_stream_hint(),
            events,
            now,
            cx,
        ),
        stream_row(
            "admin-nats-voice-reports",
            tr::admin::nats_voice_report_stream(),
            tr::admin::nats_voice_report_stream_hint(),
            memory.voice_report_stream.as_ref(),
            now,
            cx,
        ),
    ];
    v_flex()
        .gap_3()
        .child(
            v_flex().text_sm().child(div().child(summary)).child(
                div()
                    .text_color(tokens.ink_muted)
                    .child(tr::admin::nats_memory_hint()),
            ),
        )
        .children(memory.monitor_unreachable.then(|| {
            caution(
                "admin-nats-monitor",
                tr::admin::nats_monitor_unreachable(),
                cx,
            )
        }))
        .children(full.then(|| caution("admin-nats-full", tr::admin::nats_event_stream_full(), cx)))
        .child(table(
            TableShape {
                id: "admin-nats-streams".into(),
                label: tr::admin::nats_streams(),
                heads: vec![
                    Head::text(tr::admin::nats_stream(), Width::Share(1.)),
                    Head::text(tr::admin::nats_stream_holds(), Width::Fixed(140.)).numeric(),
                    Head::text(tr::admin::nats_stream_size(), Width::Fixed(160.)).numeric(),
                    Head::text(tr::admin::nats_stream_messages(), Width::Fixed(100.)).numeric(),
                    Head::text(tr::admin::nats_stream_oldest(), Width::Fixed(140.)),
                ],
                dimmed: false,
                skeleton_rows: 0,
            },
            rows,
            cx,
        ))
        .into_any_element()
}

/// A stream's row; one NATS is without says so in its figures' place.
fn stream_row(
    id: &'static str,
    name: String,
    hint: String,
    stream: Option<&NatsStreamMemory>,
    now: i64,
    cx: &App,
) -> (ElementId, Vec<Cell>) {
    let title = named(&name, &hint, cx);
    let Some(stream) = stream else {
        return (
            ElementId::from(id),
            vec![
                title,
                Cell::text(tr::admin::nats_stream_missing()),
                Cell::text(""),
                Cell::text(""),
                Cell::text(""),
            ],
        );
    };
    let size = |bytes: i64| figures::bytes(u64::try_from(bytes).unwrap_or(0));
    #[allow(clippy::cast_precision_loss)]
    let held = tr::admin::nats_stream_holds_of(
        size(stream.bytes),
        figures::share(stream.bytes as f64, stream.max_bytes as f64),
    );
    let sized = if stream.automatic {
        tr::admin::nats_stream_automatic(size(stream.max_bytes))
    } else {
        tr::admin::nats_stream_set(size(stream.max_bytes))
    };
    let oldest = stream
        .oldest_at
        .map_or_else(tr::admin::nats_stream_empty, |at| {
            figures::ago(at.timestamp_millis(), now)
        });
    (
        ElementId::from(id),
        vec![
            title,
            Cell::text(held),
            Cell::text(sized),
            Cell::text(figures::count(stream.messages)),
            Cell::text(oldest),
        ],
    )
}

impl Render for FleetHealth {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = self.read.error.clone().map(|error| {
            let view = cx.entity().downgrade();
            read_failed(
                "admin-fleet",
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            )
        });
        // Ids are shown to everyone while a voice server reports under the wrong one, since
        // fixing it means copying the right one.
        let show_ids = copy_id::on(&self.sync)
            || self
                .read
                .data
                .as_ref()
                .is_some_and(|fleet| !fleet.unregistered_voice_servers.is_empty());
        section(
            "admin-fleet",
            tr::admin::fleet(),
            Some(tr::admin::fleet_updated()),
            cx,
        )
        .children(failure)
        .child(subheading(
            "admin-api-servers-heading",
            tr::admin::api_servers(),
            cx,
        ))
        .child(self.api_servers(cx))
        .child(subheading(
            "admin-voice-health-heading",
            tr::admin::voice_servers(),
            cx,
        ))
        .child(self.voice_servers(show_ids, cx))
        .children(self.unregistered(cx))
        .child(self.latency.clone())
        .children(self.nats(cx))
    }
}

fn range_name(range: LatencyRange) -> String {
    match range {
        LatencyRange::OneHour => tr::admin::latency_ranges::one_hour(),
        LatencyRange::OneDay => tr::admin::latency_ranges::one_day(),
        LatencyRange::SevenDays => tr::admin::latency_ranges::seven_days(),
    }
}

/// What the servers time, each charted on a scale of its own: the waits are usually far
/// shorter than the statements and would lie flat beneath them on one.
#[derive(Clone, Copy)]
enum Timed {
    Queries,
    PoolWaits,
}

impl Timed {
    const ALL: [Timed; 2] = [Timed::Queries, Timed::PoolWaits];

    fn key(self) -> &'static str {
        match self {
            Timed::Queries => "queries",
            Timed::PoolWaits => "pool-waits",
        }
    }

    fn title(self) -> String {
        match self {
            Timed::Queries => tr::admin::latency_queries(),
            Timed::PoolWaits => tr::admin::latency_pool_waits(),
        }
    }

    fn hint(self) -> String {
        match self {
            Timed::Queries => tr::admin::latency_queries_hint(),
            Timed::PoolWaits => tr::admin::latency_pool_waits_hint(),
        }
    }

    fn of(self, point: &DatabaseLatencyPoint) -> Option<&LatencyFigures> {
        match self {
            Timed::Queries => point.queries.as_ref(),
            Timed::PoolWaits => point.pool_waits.as_ref(),
        }
    }
}

/// A step's percentiles, in the order their lines are drawn and their colours given.
#[derive(Clone, Copy)]
enum Percentile {
    Median,
    P95,
    P99,
}

impl Percentile {
    const ALL: [Percentile; 3] = [Percentile::Median, Percentile::P95, Percentile::P99];

    fn name(self) -> String {
        match self {
            Percentile::Median => tr::admin::latency_median(),
            Percentile::P95 => tr::admin::latency_p95(),
            Percentile::P99 => tr::admin::latency_p99(),
        }
    }

    fn color(self, cx: &App) -> Hsla {
        let tokens = cx.tokens();
        match self {
            Percentile::Median => tokens.chart_1,
            Percentile::P95 => tokens.chart_2,
            Percentile::P99 => tokens.chart_3,
        }
        .into()
    }

    fn of(self, figures: &LatencyFigures) -> i64 {
        match self {
            Percentile::Median => figures.median_micros,
            Percentile::P95 => figures.p95_micros,
            Percentile::P99 => figures.p99_micros,
        }
    }
}

/// How long the database has taken over a range, as every server together saw it: the median
/// and the 95th and 99th percentiles of statements' round trips, and of waits for a pooled
/// connection, as two charts sharing one row of range buttons. Shows nothing on a deployment
/// that keeps no such record.
pub struct Latency {
    sync: Sync,
    io: Io,
    range: LatencyRange,
    /// The last answer and the range it was of, kept drawn, faded, while another loads; `None`
    /// within it when the deployment keeps no record.
    read: Read<(LatencyRange, Option<DatabaseLatency>)>,
    as_table: bool,
    _every: Task<()>,
}

fn latency_of(view: &mut Latency) -> &mut Read<(LatencyRange, Option<DatabaseLatency>)> {
    &mut view.read
}

impl Latency {
    fn new(sync: Sync, io: Io, window: &Window, cx: &mut Context<Self>) -> Self {
        let mut view = Latency {
            sync,
            io,
            range: LatencyRange::OneHour,
            read: Read::default(),
            as_table: false,
            _every: every(window, cx, LATENCY_REFRESH, Latency::reload),
        };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let sync = self.sync.clone();
        let range = self.range;
        let load = {
            let sync = sync.clone();
            async move { Ok((range, sync.database_latency(range).await?)) }
        };
        self.read.start(cx, &sync, latency_of, load);
    }

    fn choose(&mut self, range: LatencyRange, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.reload(cx);
            cx.notify();
        }
    }

    /// How a step is named in the readout and the table, by the reader's clock.
    fn describe(&self, range: LatencyRange) -> Rc<dyn Fn(i64) -> String> {
        let io = self.io.clone();
        Rc::new(move |at| match range {
            LatencyRange::OneHour => i18n::time_of_day(io.local_time(at)),
            LatencyRange::OneDay | LatencyRange::SevenDays => {
                i18n::month_day_time(io.local_time(at))
            }
        })
    }

    /// How a step is named along the axis: its time within a day, its day beyond.
    fn axis_date(&self, range: LatencyRange) -> Rc<dyn Fn(i64) -> String> {
        let io = self.io.clone();
        Rc::new(move |at| match range {
            LatencyRange::OneHour | LatencyRange::OneDay => i18n::time_of_day(io.local_time(at)),
            LatencyRange::SevenDays => figures::month_day(io.local_time(at)),
        })
    }

    fn figure(
        &self,
        timed: Timed,
        shown: Option<(LatencyRange, &DatabaseLatency)>,
        cx: &App,
    ) -> AnyElement {
        let id = format!("admin-latency-{}", timed.key());
        let head = caption(&id, timed.title(), Some(timed.hint()), cx);
        let panel = panel(SharedString::from(id.clone()), cx).child(head);
        let Some((range, latency)) = shown else {
            return panel
                .child(
                    waiting::loading(SharedString::from(format!("{id}-loading")))
                        .child(waiting::skeleton().h(px(192.)).w_full()),
                )
                .into_any_element();
        };
        let dimmed = range != self.range;
        let recorded: Vec<(i64, &LatencyFigures)> = latency
            .points
            .iter()
            .filter_map(|point| Some((point.at.timestamp_millis(), timed.of(point)?)))
            .collect();
        if recorded.is_empty() {
            return panel
                .child(note(
                    SharedString::from(format!("{id}-none")),
                    tr::admin::latency_none(),
                    cx,
                ))
                .into_any_element();
        }
        let describe = self.describe(range);
        if self.as_table {
            let mut heads = vec![
                Head::text(tr::admin::when(), Width::Share(1.)),
                Head::text(tr::admin::latency_count(), Width::Fixed(80.)).numeric(),
            ];
            heads.extend(
                Percentile::ALL
                    .map(|percentile| Head::text(percentile.name(), Width::Fixed(96.)).numeric()),
            );
            #[allow(clippy::cast_precision_loss)]
            let rows = recorded
                .iter()
                .rev()
                .map(|(at, figures)| {
                    let mut cells = vec![
                        Cell::text(describe(*at)),
                        Cell::text(figures::count(figures.count)),
                    ];
                    cells.extend(Percentile::ALL.map(|percentile| {
                        Cell::text(figures::duration(percentile.of(figures) as f64))
                    }));
                    (
                        ElementId::from(SharedString::from(format!("{id}-{at}"))),
                        cells,
                    )
                })
                .collect();
            return panel
                .child(table(
                    TableShape {
                        id: SharedString::from(format!("{id}-table")),
                        label: timed.title(),
                        heads,
                        dimmed,
                        skeleton_rows: 0,
                    },
                    rows,
                    cx,
                ))
                .into_any_element();
        }
        #[allow(clippy::cast_precision_loss)]
        let series = Percentile::ALL
            .map(|percentile| ChartSeries {
                name: percentile.name().into(),
                color: percentile.color(cx),
                values: latency
                    .points
                    .iter()
                    .map(|point| timed.of(point).map(|figures| percentile.of(figures) as f64))
                    .collect(),
            })
            .to_vec();
        panel
            .child(
                LineChart::new(
                    SharedString::from(format!("{id}-chart")),
                    tr::admin::chart_label(timed.title(), range_name(range)),
                    latency
                        .points
                        .iter()
                        .map(|point| point.at.timestamp_millis())
                        .collect(),
                    series,
                    describe,
                    self.axis_date(range),
                )
                .values(Rc::new(figures::duration))
                .dimmed(dimmed),
            )
            .into_any_element()
    }
}

impl Render for Latency {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match &self.read.data {
            Some((_, None)) => return div().into_any_element(),
            Some((range, Some(latency))) => Some((*range, latency)),
            None => None,
        };
        let view = cx.entity().downgrade();
        let ranges = choice_row(
            "admin-latency-range",
            tr::admin::growth_range(),
            LatencyRange::ALL
                .into_iter()
                .map(|range| (range, range_name(range)))
                .collect(),
            self.range,
            {
                let view = view.clone();
                move |range, _, cx| {
                    let _ = view.update(cx, |view, cx| view.choose(range, cx));
                }
            },
            cx,
        );
        let toggle = table_toggle(
            "admin-latency",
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
        let failure = self.read.error.clone().map(|error| {
            read_failed(
                "admin-latency",
                error,
                move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.reload(cx));
                },
                cx,
            )
        });
        let figures = (shown.is_some() || self.read.error.is_none()).then(|| {
            h_flex()
                .flex_wrap()
                .items_stretch()
                .gap_3()
                .children(Timed::ALL.map(|timed| self.figure(timed, shown, cx)))
        });
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .child(subheading(
                        "admin-latency-heading",
                        tr::admin::database_latency(),
                        cx,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.tokens().ink_muted)
                            .child(tr::admin::database_latency_hint()),
                    ),
            )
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
            .children(figures)
            .into_any_element()
    }
}
