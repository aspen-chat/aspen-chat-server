//! The dashboard's figures as the shown locale writes them (`useFigures` in the TypeScript
//! client): counts, headline counts, rates, sizes, shares, durations, and days. Their formatters
//! are made the first time a figure is written in a language, since only the dashboard writes
//! them.

use super::{ENGLISH, LocalTime, current};
use fixed_decimal::{Decimal, FloatPrecision, SignedRoundingMode, UnsignedRoundingMode};
use icu_experimental::dimension::units::categorized_formatter::CategorizedFormatter;
use icu_experimental::measure::category::Duration;
use icu_experimental::relativetime::options::Numeric;
use icu_experimental::relativetime::{
    RelativeTimeFormatter, RelativeTimeFormatterOptions, RelativeTimeFormatterPreferences,
};
use icu_locale_core::Locale;
use writeable::Writeable as _;

type NarrowUnit = CategorizedFormatter<Duration>;

pub(super) struct Figures {
    compact: icu_decimal::CompactDecimalFormatter,
    percent: icu_experimental::dimension::percent::formatter::PercentFormatter<
        icu_decimal::DecimalFormatter,
    >,
    /// `Dec 14, 2026` in English.
    dates: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMD>,
    /// `Dec 14` in English.
    month_days: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::MD>,
    /// `Dec 2026` in English.
    months: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YM>,
    /// `Dec 26` in English.
    short_months: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YM>,
    /// `Dec 14, 2026, 3:05:09 PM` in English.
    instants: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMDT>,
    microseconds: NarrowUnit,
    milliseconds: NarrowUnit,
    seconds: NarrowUnit,
    days: NarrowUnit,
    hours: NarrowUnit,
    minutes: NarrowUnit,
    /// `yesterday`, `3 days ago` in English, and so for hours, minutes, and seconds.
    days_ago: RelativeTimeFormatter,
    hours_ago: RelativeTimeFormatter,
    minutes_ago: RelativeTimeFormatter,
    seconds_ago: RelativeTimeFormatter,
}

/// Makes a formatter in `locale`, or in English where compiled data has none for it.
fn either<T, E>(locale: &Locale, make: impl Fn(&Locale) -> Result<T, E>) -> T {
    make(locale)
        .or_else(|_| make(&ENGLISH.parse().expect("en is a locale")))
        .unwrap_or_else(|_| panic!("compiled data has English's figures"))
}

/// A formatter of how long ago in one unit, saying `yesterday` and `now` where the locale has
/// words for them (`numeric: "auto"`).
fn relative<E>(
    locale: &Locale,
    make: fn(
        RelativeTimeFormatterPreferences,
        RelativeTimeFormatterOptions,
    ) -> Result<RelativeTimeFormatter, E>,
) -> RelativeTimeFormatter {
    either(locale, |locale| {
        make(
            locale.into(),
            RelativeTimeFormatterOptions::default().with_numeric(Numeric::Auto),
        )
    })
}

impl Figures {
    pub(super) fn of(locale: &Locale) -> Figures {
        use icu_datetime::fieldsets;
        use icu_experimental::dimension::units::options::{UnitsFormatterOptions, Width};
        let narrow = |unit: fn()
            -> icu_experimental::measure::category::CategorizedMeasureUnit<
            Duration,
        >| {
            either(locale, |locale| {
                NarrowUnit::try_new_core(
                    locale.into(),
                    unit(),
                    UnitsFormatterOptions::from(Width::Narrow),
                )
            })
        };
        Figures {
            compact: either(locale, |locale| {
                icu_decimal::CompactDecimalFormatter::try_new_short(
                    locale.into(),
                    Default::default(),
                )
            }),
            percent: either(locale, |locale| {
                icu_experimental::dimension::percent::formatter::PercentFormatter::try_new(
                    locale.into(),
                    Default::default(),
                )
            }),
            dates: either(locale, |locale| {
                icu_datetime::DateTimeFormatter::try_new(locale.into(), fieldsets::YMD::medium())
            }),
            month_days: either(locale, |locale| {
                icu_datetime::DateTimeFormatter::try_new(locale.into(), fieldsets::MD::medium())
            }),
            months: either(locale, |locale| {
                icu_datetime::DateTimeFormatter::try_new(locale.into(), fieldsets::YM::medium())
            }),
            short_months: either(locale, |locale| {
                icu_datetime::DateTimeFormatter::try_new(
                    locale.into(),
                    fieldsets::YM::medium().with_year_style(icu_datetime::options::YearStyle::Auto),
                )
            }),
            instants: either(locale, |locale| {
                icu_datetime::DateTimeFormatter::try_new(
                    locale.into(),
                    fieldsets::YMD::medium().with_time_hms(),
                )
            }),
            microseconds: narrow(Duration::microsecond),
            milliseconds: narrow(Duration::millisecond),
            seconds: narrow(Duration::second),
            days: narrow(Duration::day),
            hours: narrow(Duration::hour),
            minutes: narrow(Duration::minute),
            days_ago: relative(locale, RelativeTimeFormatter::try_new_long_day),
            hours_ago: relative(locale, RelativeTimeFormatter::try_new_long_hour),
            minutes_ago: relative(locale, RelativeTimeFormatter::try_new_long_minute),
            seconds_ago: relative(locale, RelativeTimeFormatter::try_new_long_second),
        }
    }
}

fn with<T>(write: impl FnOnce(&Figures) -> T) -> T {
    let shown = current();
    write(shown.figures())
}

fn decimal(value: f64) -> Decimal {
    Decimal::try_from_f64(value, FloatPrecision::RoundTrip).unwrap_or_default()
}

/// `value` rounded to at most `digits` places after the point, trailing zeros dropped.
fn places(value: f64, digits: i16) -> Decimal {
    let mut decimal = decimal(value);
    decimal.round_with_mode(
        -digits,
        SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfEven),
    );
    decimal.trim_end();
    decimal
}

/// `value` rounded to `digits` significant digits, trailing zeros dropped.
fn significant(value: f64, digits: i16) -> Decimal {
    let mut decimal = decimal(value);
    let magnitude = decimal.absolute.nonzero_magnitude_start();
    decimal.round_with_mode(
        magnitude - digits + 1,
        SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfEven),
    );
    decimal.trim_end();
    decimal
}

/// A count in a table's column, whole.
pub fn count(n: i64) -> String {
    super::number(n)
}

/// A count as a headline figure: exact below ten thousand, compact above (`12.9K` in English).
pub fn headline(n: i64) -> String {
    if n < 10_000 {
        return count(n);
    }
    with(|figures| {
        let compact = &figures.compact;
        #[allow(clippy::cast_precision_loss)]
        let value = n as f64;
        // To one place after the point, as `maximumFractionDigits: 1` writes it; rounding up
        // may reach the next unit (999,960 is 1M, not 1000K).
        let significand = |exponent: u8| places(value / 10f64.powi(i32::from(exponent)), 1);
        let magnitude = Decimal::from(n).absolute.nonzero_magnitude_start();
        let mut exponent = compact.compact_exponent_for_magnitude(magnitude);
        let rounded = significand(exponent).absolute.nonzero_magnitude_start();
        let reached = compact.compact_exponent_for_magnitude(rounded + i16::from(exponent));
        if reached != exponent {
            exponent = reached;
        }
        match compact.format_with_exponent(&significand(exponent), exponent) {
            Ok(written) => written.write_to_string().into_owned(),
            Err(_) => count(n),
        }
    })
}

/// A rate, to one place after the point.
pub fn rate(value: f64) -> String {
    let decimal = places(value, 1);
    current().numbers.format(&decimal).to_string()
}

/// A size in bytes, in the largest binary unit that keeps it at one or more, to one place.
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    #[allow(clippy::cast_precision_loss)]
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    format!("{} {}", rate(value), UNITS[unit])
}

/// A size in bytes in the largest of B, kB, MB, GB, and TB (powers of 1000) that keeps it at one
/// or more, bytes whole and the rest to one place after the point rounded half away from zero, as
/// the TypeScript client's `formatSize` writes it through `Intl.NumberFormat`
/// (`spec/size_vectors.json`). Rounding may reach 1000 of a unit (999,960 bytes is `1,000 kB`),
/// as there. ICU4X's compiled data has no units of digital size, so the units are written here as
/// CLDR writes them in every language the app has, which a test holds.
pub fn size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", " kB", " MB", " GB", " TB"];
    #[allow(clippy::cast_precision_loss)]
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1000. && unit < UNITS.len() - 1 {
        value /= 1000.;
        unit += 1;
    }
    let mut written = decimal(value);
    written.round_with_mode(
        if unit == 0 { 0 } else { -1 },
        SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand),
    );
    written.trim_end();
    format!("{}{}", current().numbers.format(&written), UNITS[unit])
}

/// `part` of `whole` as a whole percentage; none of nothing is 0%.
pub fn share(part: f64, whole: f64) -> String {
    let ratio = if whole > 0. { part / whole } else { 0. };
    let percent = places(ratio * 100., 0);
    with(|figures| {
        figures
            .percent
            .format(&percent)
            .write_to_string()
            .into_owned()
    })
}

/// A duration given in microseconds, in the largest of µs, ms, and s that keeps it at one or
/// more: whole microseconds, else three significant digits.
pub fn duration(micros: f64) -> String {
    with(|figures| {
        let (unit, value) = if micros < 1_000. {
            (&figures.microseconds, places(micros, 0))
        } else if micros < 1_000_000. {
            (&figures.milliseconds, significant(micros / 1_000., 3))
        } else {
            (&figures.seconds, significant(micros / 1_000_000., 3))
        };
        unit.format_fixed_decimal(&value)
            .write_to_string()
            .into_owned()
    })
}

/// How long from `since_ms` to `now_ms`, in its two largest units (`3d 4h`, `12m`).
pub fn since(since_ms: i64, now_ms: i64) -> String {
    let total = ((now_ms - since_ms) / 1000).max(0);
    let (days, hours, minutes) = (total / 86_400, total % 86_400 / 3_600, total % 3_600 / 60);
    with(|figures| {
        let write = |unit: &NarrowUnit, n: i64| {
            unit.format_fixed_decimal(&Decimal::from(n))
                .write_to_string()
                .into_owned()
        };
        if days > 0 {
            format!(
                "{} {}",
                write(&figures.days, days),
                write(&figures.hours, hours)
            )
        } else if hours > 0 {
            format!(
                "{} {}",
                write(&figures.hours, hours),
                write(&figures.minutes, minutes)
            )
        } else {
            write(&figures.minutes, minutes)
        }
    })
}

/// How long ago `at_ms` was from `now_ms`, in the largest of days, hours, minutes, and seconds
/// that reaches one (`5 minutes ago`, `yesterday` in English).
pub fn ago(at_ms: i64, now_ms: i64) -> String {
    let seconds = ((at_ms - now_ms) as f64 / 1000.).round();
    with(|figures| {
        let steps = [
            (&figures.days_ago, 86_400.),
            (&figures.hours_ago, 3_600.),
            (&figures.minutes_ago, 60.),
        ];
        for (formatter, size) in steps {
            if seconds.abs() >= size {
                return write_relative(formatter, (seconds / size).round());
            }
        }
        write_relative(&figures.seconds_ago, seconds)
    })
}

fn write_relative(formatter: &RelativeTimeFormatter, value: f64) -> String {
    #[allow(clippy::cast_possible_truncation)]
    let whole = value as i64;
    formatter
        .format(Decimal::from(whole))
        .write_to_string()
        .into_owned()
}

/// A day as the reader's clock has it: `Dec 14, 2026` in English. Empty for a moment no
/// calendar holds.
pub fn day(at: LocalTime) -> String {
    at.fields()
        .map(|(date, _)| with(|figures| figures.dates.format(&date).to_string()))
        .unwrap_or_default()
}

/// A moment to the second as the reader's clock has it, as `{ dateStyle: "medium", timeStyle:
/// "medium" }` writes it: `Dec 14, 2026, 3:05:09 PM` in English. Empty for a moment no calendar
/// holds.
pub fn instant(at: LocalTime) -> String {
    at.fields()
        .map(|(date, time)| {
            with(|figures| {
                figures
                    .instants
                    .format(&icu_time::DateTime { date, time })
                    .to_string()
            })
        })
        .unwrap_or_default()
}

/// A day of the year as the reader's clock has it: `Dec 14` in English. Empty for a moment no
/// calendar holds.
pub fn month_day(at: LocalTime) -> String {
    at.fields()
        .map(|(date, _)| with(|figures| figures.month_days.format(&date).to_string()))
        .unwrap_or_default()
}

fn utc(at_ms: i64) -> LocalTime {
    LocalTime {
        at_ms,
        offset_seconds: 0,
    }
}

/// A day of UTC's calendar, as a chart's step is named: `Dec 14` in English.
pub fn utc_month_day(at_ms: i64) -> String {
    utc(at_ms)
        .fields()
        .map(|(date, _)| with(|figures| figures.month_days.format(&date).to_string()))
        .unwrap_or_default()
}

/// A month of UTC's calendar: `Dec 2026` in English.
pub fn utc_month(at_ms: i64) -> String {
    utc(at_ms)
        .fields()
        .map(|(date, _)| with(|figures| figures.months.format(&date).to_string()))
        .unwrap_or_default()
}

/// A month of UTC's calendar along a chart's axis, its year as short as the locale writes it.
pub fn utc_short_month(at_ms: i64) -> String {
    utc(at_ms)
        .fields()
        .map(|(date, _)| with(|figures| figures.short_months.format(&date).to_string()))
        .unwrap_or_default()
}

/// A time of day of UTC's calendar, as a chart of an hour's or a day's steps names each.
pub fn utc_time_of_day(at_ms: i64) -> String {
    super::time_of_day(utc(at_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{resolve, show};

    #[test]
    fn figures_read_as_the_typescript_clients_in_english() {
        show(resolve(ENGLISH, &[]));
        assert_eq!(count(12_345), "12,345");
        assert_eq!(headline(9_999), "9,999");
        assert_eq!(headline(12_900), "12.9K");
        assert_eq!(headline(12_960), "13K");
        assert_eq!(headline(999_960), "1M");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(3 * 1024 * 1024), "3 MiB");
        assert_eq!(share(1., 3.), "33%");
        assert_eq!(share(1., 0.), "0%");
        assert_eq!(duration(850.), "850μs");
        assert_eq!(duration(1_234.), "1.23ms");
        assert_eq!(duration(2_500_000.), "2.5s");
        assert_eq!(rate(2.25), "2.2");
        assert_eq!(since(0, 90_061_000), "1d 1h");
        assert_eq!(since(0, 125_000), "2m");
        assert_eq!(ago(0, 300_000), "5 minutes ago");
        assert_eq!(ago(0, 90_000_000), "yesterday");
        assert_eq!(ago(0, 0), "now");
        // 2026-12-14T00:00:00Z
        let at = 1_797_206_400_000;
        assert_eq!(utc_month_day(at), "Dec 14");
        assert_eq!(utc_month(at), "Dec 2026");
        assert_eq!(
            day(LocalTime {
                at_ms: at,
                offset_seconds: -3600
            }),
            "Dec 13, 2026"
        );
    }
}
