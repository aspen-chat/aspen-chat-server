use std::cell::{Cell, RefCell};

/// The largest offset taken from a [`ClockOffsetStore`], thirty days either way. A device's
/// clock is wrong by minutes, hours, or a mistyped day or month; anything further is taken for a
/// damaged store and the clock starts from zero.
pub const CLOCK_OFFSET_MAX_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Where a deployment's clock offset is kept between runs, one store per deployment. Like the
/// device credential it outlives sign-outs: it describes the device and the deployment, not who
/// is signed in.
pub trait ClockOffsetStore {
    /// The offset last saved, in milliseconds, or `None` when none is kept or it cannot be read.
    fn load(&self) -> Option<i64>;
    fn save(&self, offset_ms: i64);
}

#[derive(Default)]
pub struct MemoryClockOffsetStore(RefCell<Option<i64>>);

impl ClockOffsetStore for MemoryClockOffsetStore {
    fn load(&self) -> Option<i64> {
        *self.0.borrow()
    }

    fn save(&self, offset_ms: i64) {
        *self.0.borrow_mut() = Some(offset_ms);
    }
}

/// One deployment's clock as this device reckons it: the device's own, moved by how far the
/// deployment's stood from it when its event stream last said (`serverTime` on `ready`). Every
/// time the deployment stamped (a ring's `until`, a token's expiry, a poll's `closesAt`) is
/// judged against this clock, never the device's own, so a device whose clock is wrong reaches
/// the answer one whose clock is right does.
///
/// Until this run's first `ready` the offset is the one the last run saved (`restored`), or zero
/// where none is kept: the two clocks are then taken to agree, as they are for a deployment
/// whose `ready` carries no `serverTime`. Each `ready` replaces the offset and saves it. It is
/// short of the truth by the time the frame spent on its way, which makes this clock late by that
/// much and no more.
pub struct ServerClock {
    store: Option<Box<dyn ClockOffsetStore>>,
    offset_ms: Cell<i64>,
    restored: Cell<bool>,
    heard: Cell<bool>,
}

impl ServerClock {
    pub fn new(store: Option<Box<dyn ClockOffsetStore>>) -> Self {
        let kept = store
            .as_ref()
            .and_then(|store| store.load())
            .filter(|offset| offset.abs() <= CLOCK_OFFSET_MAX_MS);
        ServerClock {
            store,
            offset_ms: Cell::new(kept.unwrap_or(0)),
            restored: Cell::new(kept.is_some()),
            heard: Cell::new(false),
        }
    }

    /// How far the deployment's clock is ahead of the device's, in milliseconds; negative behind.
    pub fn offset_ms(&self) -> i64 {
        self.offset_ms.get()
    }

    /// Whether a `ready` has been taken this run, so the offset is the deployment's answer (its
    /// silence included) and not the assumption made before one or an earlier run's. What cannot
    /// be undone, such as dropping a mute as run out, waits for this.
    pub fn heard(&self) -> bool {
        self.heard.get()
    }

    /// Whether the offset is the one an earlier run saved, which no `ready` of this run has
    /// replaced yet. It is the best reading there is for what can be judged again (a token's
    /// expiry, a countdown), and never stands in for `heard`.
    pub fn restored(&self) -> bool {
        self.restored.get()
    }

    /// Takes the deployment's time from a `ready` frame received at `received_at_ms` by the
    /// device's clock, and saves the offset for the next run. `None`, or text that is not a
    /// time, is a deployment that does not say: the offset returns to zero.
    pub fn note(&self, server_time: Option<&str>, received_at_ms: i64) {
        let said = server_time
            .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
            .map(|time| time.timestamp_millis());
        let offset = said.map_or(0, |said| said - received_at_ms);
        self.offset_ms.set(offset);
        self.heard.set(true);
        self.restored.set(false);
        if let Some(store) = &self.store {
            store.save(offset);
        }
    }

    /// The deployment's time at `device_ms`, a reading of the device's clock.
    pub fn at(&self, device_ms: i64) -> i64 {
        device_ms + self.offset_ms.get()
    }
}
