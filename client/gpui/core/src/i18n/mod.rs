//! The strings people read, in the language the app shows. The catalogue is the TypeScript
//! client's (`client/packages/app/src/i18n/locales/`), read as written: English, each translation
//! of it, and two pseudo-locales made from English at run time, `en-XA` (every letter accented
//! and every word lengthened, in brackets) and `ar-XB` (every word set right to left), whose text
//! transforms are the server's (`aspen_locale`), and which `spec/pseudo_locale_vectors.json`
//! holds to the TypeScript client's. `tr` has a function for each string; `parts` writes one
//! whose arguments stand for something other than text (a person's chip, a link).

pub mod figures;
pub mod icu;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use icu::{Element, Parsed, Selector};
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRuleType, PluralRules, PluralRulesOptions};

include!(concat!(env!("OUT_DIR"), "/catalogue.rs"));

/// A string of the catalogue, by the dotted path of its key in `en.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(pub &'static str);

/// What fills one of a template's arguments.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Text(String),
    Number(f64),
    /// Something drawn in the argument's place by whoever asked for the [`parts`].
    Slot,
}

impl Value {
    pub fn text(value: impl std::fmt::Display) -> Value {
        Value::Text(value.to_string())
    }

    pub fn number(value: impl IntoNumber) -> Value {
        Value::Number(value.into_number())
    }
}

/// A number a template's `plural` or `number` takes. Counts are integers; nothing the
/// catalogue counts passes 2^53, past which an `f64` loses whole numbers.
pub trait IntoNumber {
    fn into_number(self) -> f64;
}

macro_rules! into_number {
    ($($t:ty),*) => {$(
        impl IntoNumber for $t {
            #[allow(clippy::cast_precision_loss, clippy::cast_lossless)]
            fn into_number(self) -> f64 {
                self as f64
            }
        }
    )*};
}
into_number!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize, f32, f64);

/// A piece of a written template.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    /// The argument of this name, given as [`Value::Slot`].
    Slot(String),
}

/// The catalogue tags the app has, English first: English, each translation on disk, and the two
/// pseudo-locales.
pub fn languages() -> Vec<&'static str> {
    CATALOGUES
        .iter()
        .map(|(tag, _)| *tag)
        .chain([ACCENTED, MIRRORED])
        .collect()
}

/// English with every letter accented and every word lengthened, in brackets.
pub const ACCENTED: &str = aspen_locale::ACCENTED;
/// English with every word set right to left.
pub const MIRRORED: &str = aspen_locale::MIRRORED;
/// The language choice that follows the platform's languages.
pub const AUTOMATIC: &str = "automatic";
const ENGLISH: &str = "en";

/// Languages written right to left, by primary subtag.
const RIGHT_TO_LEFT: &[&str] = &["ar", "ckb", "dv", "fa", "he", "ps", "sd", "ug", "ur", "yi"];

/// Which way the shown language's text runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

/// What a language choice comes to on this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The catalogue shown.
    pub language: &'static str,
    /// The locale numbers, dates, and plurals are written in: the platform's own variant of the
    /// catalogue's language when it has one (`en-GB`), so it never mixes two languages.
    pub locale: String,
    /// What servers are asked to write in, most preferred first.
    pub languages: Vec<String>,
    pub direction: Direction,
    /// The language unicode emoji are named in, in the picker and in completions.
    pub emoji: crate::emoji::data::EmojiLanguage,
}

fn primary(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The catalogue `choice` names, or for [`AUTOMATIC`] (or any tag the app lacks) the first of
/// `platform` (the system's languages, most preferred first) that the app has, matched whole and
/// then by language (`en-GB` shows `en`); English when none is. A pseudo-locale is only ever
/// matched whole.
pub fn resolve(choice: &str, platform: &[String]) -> Resolved {
    let all = languages();
    let pseudo = |tag: &str| tag == ACCENTED || tag == MIRRORED;
    let language = all
        .iter()
        .copied()
        .find(|l| *l == choice)
        .or_else(|| {
            platform.iter().find_map(|tag| {
                all.iter()
                    .copied()
                    .find(|l| l.eq_ignore_ascii_case(tag))
                    .or_else(|| {
                        all.iter()
                            .copied()
                            .find(|l| !pseudo(l) && *l == primary(tag))
                    })
            })
        })
        .unwrap_or(ENGLISH);
    let locale = if pseudo(language) {
        language.to_owned()
    } else {
        platform
            .iter()
            .find(|tag| primary(tag) == language)
            .map(|tag| tag.replace('_', "-"))
            .unwrap_or_else(|| language.to_owned())
    };
    let languages = if locale == language {
        vec![language.to_owned()]
    } else {
        vec![locale.clone(), language.to_owned()]
    };
    let direction = if language == MIRRORED || RIGHT_TO_LEFT.contains(&primary(language).as_str()) {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    };
    Resolved {
        language,
        locale,
        languages,
        direction,
        emoji: crate::emoji::data::language_for(choice, platform),
    }
}

/// One language's templates, parsed as first written, and what writes their numbers.
struct Shown {
    resolved: Resolved,
    /// Templates in the shown language, by key; a key it lacks reads in English.
    own: HashMap<&'static str, String>,
    english: Rc<HashMap<&'static str, String>>,
    parsed: RefCell<HashMap<&'static str, Rc<Option<Parsed>>>>,
    plurals: PluralRules,
    ordinals: PluralRules,
    english_plurals: PluralRules,
    numbers: icu_decimal::DecimalFormatter,
    /// A date alone: `Dec 14, 2026` in English.
    dates: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMD>,
    /// Percentages: `110%` in English, `110 %` in Spanish.
    percents: icu_experimental::dimension::percent::formatter::PercentFormatter<
        icu_decimal::DecimalFormatter,
    >,
    /// A date written out: `December 14, 2026` in English.
    long_dates: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMD>,
    /// A date and a time of day: `Dec 14, 2026, 3:05 PM` in English.
    date_times: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMDT>,
    /// A day of the year and a time of day: `Dec 14, 3:05 PM` in English.
    month_day_times: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::MDT>,
    /// A time of day alone: `3:05 PM` in English.
    times: icu_datetime::NoCalendarFormatter<icu_datetime::fieldsets::T>,
    /// An hour of the day alone: `3 PM` in English.
    hours: icu_datetime::NoCalendarFormatter<icu_datetime::fieldsets::T>,
    /// A day of the week, a date, and a time of day: `Mon, Dec 14, 2026, 3:05 PM` in English.
    weekday_date_times: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMDET>,
    /// A day of the week and a date written out, and a time of day:
    /// `Monday, December 14, 2026 at 3:05 PM` in English.
    full_date_times: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMDET>,
    /// A date and time all in numbers, its year whole, as a date field holds one:
    /// `12/14/2026, 3:05 PM` in English.
    field_date_times: icu_datetime::DateTimeFormatter<icu_datetime::fieldsets::YMDT>,
    /// Lists joined as the shown locale joins things: `A, B, and C` in English.
    lists: icu_list::ListFormatter,
    /// Hours, minutes, and seconds named in full: `2 minutes` in English.
    durations: Durations,
    /// The locale figures are written in, and the dashboard's formatters, made when first asked.
    locale: Locale,
    figures: std::cell::OnceCell<figures::Figures>,
    /// Orders text as the shown language sorts it, made when first asked.
    collator: std::cell::OnceCell<icu_collator::CollatorBorrowed<'static>>,
}

thread_local! {
    static ENGLISH_TEMPLATES: Rc<HashMap<&'static str, String>> = Rc::new(flatten(CATALOGUES[0].1));
    static SHOWN: RefCell<Option<Rc<Shown>>> = const { RefCell::new(None) };
}

fn flatten(json: &str) -> HashMap<&'static str, String> {
    fn walk(
        prefix: &mut String,
        value: &serde_json::Value,
        into: &mut HashMap<&'static str, String>,
    ) {
        match value {
            serde_json::Value::Object(entries) => {
                for (key, value) in entries {
                    let len = prefix.len();
                    if !prefix.is_empty() {
                        prefix.push('.');
                    }
                    prefix.push_str(key);
                    walk(prefix, value, into);
                    prefix.truncate(len);
                }
            }
            serde_json::Value::String(text) if !text.is_empty() => {
                // Keys are those `en.json` has (`tr`'s), and live as long as the program: a
                // catalogue holds a few thousand, made once per language shown.
                into.insert(Box::leak(prefix.clone().into_boxed_str()), text.clone());
            }
            _ => {}
        }
    }
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or(serde_json::Value::Null);
    let mut into = HashMap::new();
    walk(&mut String::new(), &value, &mut into);
    into
}

fn pseudo_template(template: &str, transform: fn(&str) -> String, brackets: bool) -> String {
    let runs = match icu::parse(template) {
        Ok(parsed) => parsed.text_runs,
        Err(_) => vec![(0, template.len())],
    };
    let mut out = String::new();
    let mut written = 0;
    for (start, end) in runs {
        out.push_str(&template[written..start]);
        out.push_str(&transform(&template[start..end]));
        written = end;
    }
    out.push_str(&template[written..]);
    if brackets { format!("[{out}]") } else { out }
}

/// `template` as `en-XA` writes it: each run of its text accented, its syntax as written.
pub fn accented(template: &str) -> String {
    pseudo_template(template, aspen_locale::accented_text, true)
}

/// `template` as `ar-XB` writes it: each word of its text set right to left.
pub fn mirrored(template: &str) -> String {
    pseudo_template(template, aspen_locale::mirrored_text, false)
}

fn locale_of(tag: &str) -> Locale {
    tag.parse()
        .or_else(|_| primary(tag).parse())
        .unwrap_or_else(|_| ENGLISH.parse().expect("en is a locale"))
}

/// The long conjunction list of `locale` (`Intl.ListFormat`'s `{ style: "long", type:
/// "conjunction" }`), or English's where compiled data has none.
fn list_formatter(locale: &Locale) -> icu_list::ListFormatter {
    let options = icu_list::options::ListFormatterOptions::default()
        .with_length(icu_list::options::ListLength::Wide);
    icu_list::ListFormatter::try_new_and(locale.into(), options)
        .or_else(|_| {
            icu_list::ListFormatter::try_new_and(
                (&ENGLISH.parse::<Locale>().expect("en is a locale")).into(),
                options,
            )
        })
        .expect("compiled data has English's lists")
}

fn plural_rules(locale: &Locale, kind: PluralRuleType) -> PluralRules {
    let mut options = PluralRulesOptions::default();
    options.rule_type = Some(kind);
    PluralRules::try_new(locale.into(), options)
        .or_else(|_| {
            PluralRules::try_new(
                (&ENGLISH.parse::<Locale>().expect("en is a locale")).into(),
                options,
            )
        })
        .expect("compiled data has English's plural rules")
}

/// Shows `resolved`'s catalogue from here on; every [`format`] after reads it.
pub fn show(resolved: Resolved) {
    let english = ENGLISH_TEMPLATES.with(Rc::clone);
    let own = match resolved.language {
        ACCENTED => english.iter().map(|(k, v)| (*k, accented(v))).collect(),
        MIRRORED => english.iter().map(|(k, v)| (*k, mirrored(v))).collect(),
        ENGLISH => HashMap::new(),
        tag => CATALOGUES
            .iter()
            .find(|(t, _)| *t == tag)
            .map(|(_, json)| flatten(json))
            .unwrap_or_default(),
    };
    // A pseudo-locale writes English's plurals and numbers, as it is English.
    let plural_tag = if matches!(resolved.language, ACCENTED | MIRRORED) {
        ENGLISH
    } else {
        resolved.locale.as_str()
    };
    let locale = locale_of(plural_tag);
    let english_locale = locale_of(ENGLISH);
    let numbers = icu_decimal::DecimalFormatter::try_new((&locale).into(), Default::default())
        .or_else(|_| {
            icu_decimal::DecimalFormatter::try_new((&english_locale).into(), Default::default())
        })
        .expect("compiled data has English's number format");
    let dates = icu_datetime::DateTimeFormatter::try_new(
        (&locale).into(),
        icu_datetime::fieldsets::YMD::medium(),
    )
    .or_else(|_| {
        icu_datetime::DateTimeFormatter::try_new(
            (&english_locale).into(),
            icu_datetime::fieldsets::YMD::medium(),
        )
    })
    .expect("compiled data has English's date format");
    let date_times = icu_datetime::DateTimeFormatter::try_new(
        (&locale).into(),
        icu_datetime::fieldsets::YMD::medium().with_time_hm(),
    )
    .or_else(|_| {
        icu_datetime::DateTimeFormatter::try_new(
            (&english_locale).into(),
            icu_datetime::fieldsets::YMD::medium().with_time_hm(),
        )
    })
    .expect("compiled data has English's date format");
    let long_dates = icu_datetime::DateTimeFormatter::try_new(
        (&locale).into(),
        icu_datetime::fieldsets::YMD::long(),
    )
    .or_else(|_| {
        icu_datetime::DateTimeFormatter::try_new(
            (&english_locale).into(),
            icu_datetime::fieldsets::YMD::long(),
        )
    })
    .expect("compiled data has English's date format");
    let month_day_times = icu_datetime::DateTimeFormatter::try_new(
        (&locale).into(),
        icu_datetime::fieldsets::MD::medium().with_time_hm(),
    )
    .or_else(|_| {
        icu_datetime::DateTimeFormatter::try_new(
            (&english_locale).into(),
            icu_datetime::fieldsets::MD::medium().with_time_hm(),
        )
    })
    .expect("compiled data has English's date format");
    let times = icu_datetime::NoCalendarFormatter::try_new(
        (&locale).into(),
        icu_datetime::fieldsets::T::hm(),
    )
    .or_else(|_| {
        icu_datetime::NoCalendarFormatter::try_new(
            (&english_locale).into(),
            icu_datetime::fieldsets::T::hm(),
        )
    })
    .expect("compiled data has English's time format");
    let hour_fields = icu_datetime::fieldsets::T::short()
        .with_time_precision(icu_datetime::options::TimePrecision::Hour);
    let hours = icu_datetime::NoCalendarFormatter::try_new((&locale).into(), hour_fields)
        .or_else(|_| {
            icu_datetime::NoCalendarFormatter::try_new((&english_locale).into(), hour_fields)
        })
        .expect("compiled data has English's time format");
    let weekday_date_time_fields = icu_datetime::fieldsets::YMDE::medium().with_time_hm();
    let weekday_date_times =
        icu_datetime::DateTimeFormatter::try_new((&locale).into(), weekday_date_time_fields)
            .or_else(|_| {
                icu_datetime::DateTimeFormatter::try_new(
                    (&english_locale).into(),
                    weekday_date_time_fields,
                )
            })
            .expect("compiled data has English's date format");
    let full_date_time_fields = icu_datetime::fieldsets::YMDE::long().with_time_hm();
    let full_date_times =
        icu_datetime::DateTimeFormatter::try_new((&locale).into(), full_date_time_fields)
            .or_else(|_| {
                icu_datetime::DateTimeFormatter::try_new(
                    (&english_locale).into(),
                    full_date_time_fields,
                )
            })
            .expect("compiled data has English's date format");
    let field_fields = icu_datetime::fieldsets::YMD::short()
        .with_year_style(icu_datetime::options::YearStyle::Full)
        .with_time_hm();
    let field_date_times = icu_datetime::DateTimeFormatter::try_new((&locale).into(), field_fields)
        .or_else(|_| {
            icu_datetime::DateTimeFormatter::try_new((&english_locale).into(), field_fields)
        })
        .expect("compiled data has English's date format");
    let percents = icu_experimental::dimension::percent::formatter::PercentFormatter::try_new(
        (&locale).into(),
        Default::default(),
    )
    .or_else(|_| {
        icu_experimental::dimension::percent::formatter::PercentFormatter::try_new(
            (&english_locale).into(),
            Default::default(),
        )
    })
    .expect("compiled data has English's percent format");
    let shown = Shown {
        dates,
        percents,
        long_dates,
        date_times,
        month_day_times,
        times,
        hours,
        weekday_date_times,
        full_date_times,
        field_date_times,
        lists: list_formatter(&locale),
        durations: Durations::of(&locale),
        figures: std::cell::OnceCell::new(),
        collator: std::cell::OnceCell::new(),
        plurals: plural_rules(&locale, PluralRuleType::Cardinal),
        ordinals: plural_rules(&locale, PluralRuleType::Ordinal),
        english_plurals: plural_rules(&english_locale, PluralRuleType::Cardinal),
        numbers,
        locale,
        resolved,
        own,
        english,
        parsed: RefCell::default(),
    };
    SHOWN.with(|cell| *cell.borrow_mut() = Some(Rc::new(shown)));
}

/// What [`show`] was last given; English until it is called.
pub fn shown() -> Resolved {
    current().resolved.clone()
}

/// How `a` sorts against `b` in the shown language, as the TypeScript client's `localeCompare`
/// sorts them (by default, which is at its third level: case and accents count only where the
/// letters are the same): people's names in a list.
pub fn collate(a: &str, b: &str) -> std::cmp::Ordering {
    current().collator().compare(a, b)
}

fn current() -> Rc<Shown> {
    if let Some(shown) = SHOWN.with(|cell| cell.borrow().clone()) {
        return shown;
    }
    show(resolve(ENGLISH, &[]));
    SHOWN
        .with(|cell| cell.borrow().clone())
        .expect("show just set it")
}

impl Shown {
    fn figures(&self) -> &figures::Figures {
        self.figures
            .get_or_init(|| figures::Figures::of(&self.locale))
    }

    fn collator(&self) -> &icu_collator::CollatorBorrowed<'static> {
        self.collator.get_or_init(|| {
            let options = icu_collator::options::CollatorOptions::default();
            icu_collator::Collator::try_new((&self.locale).into(), options)
                .or_else(|_| icu_collator::Collator::try_new((&locale_of(ENGLISH)).into(), options))
                .expect("compiled data has English's collation")
        })
    }

    /// The template of `key` and whether it is in the shown language (else English's).
    fn template(&self, key: Key) -> (Option<&str>, bool) {
        match self.own.get(key.0) {
            Some(own) => (Some(own.as_str()), true),
            None => (self.english.get(key.0).map(String::as_str), false),
        }
    }

    fn parsed(&self, key: Key, template: &str) -> Rc<Option<Parsed>> {
        if let Some(known) = self.parsed.borrow().get(key.0) {
            return Rc::clone(known);
        }
        let parsed = Rc::new(icu::parse(template).ok());
        if parsed.is_none() {
            log::error!("Not a valid message template: {template:?} ({})", key.0);
        }
        let key: &'static str = self
            .english
            .get_key_value(key.0)
            .map(|(k, _)| *k)
            .unwrap_or(key.0);
        self.parsed.borrow_mut().insert(key, Rc::clone(&parsed));
        parsed
    }

    fn number(&self, value: f64) -> String {
        match fixed_decimal::Decimal::try_from_f64(value, fixed_decimal::FloatPrecision::RoundTrip)
        {
            Ok(decimal) => self.numbers.format(&decimal).to_string(),
            Err(_) => value.to_string(),
        }
    }

    fn category(&self, value: f64, ordinal: bool, in_own_language: bool) -> PluralCategory {
        let rules = if ordinal {
            &self.ordinals
        } else if in_own_language {
            &self.plurals
        } else {
            &self.english_plurals
        };
        match fixed_decimal::Decimal::try_from_f64(value, fixed_decimal::FloatPrecision::RoundTrip)
        {
            Ok(decimal) => rules.category_for(&decimal),
            Err(_) => PluralCategory::Other,
        }
    }

    fn write(
        &self,
        elements: &[Element],
        values: &[(&str, Value)],
        pound: Option<f64>,
        own: bool,
        out: &mut Vec<Part>,
    ) -> Result<(), &'static str> {
        let direction = self.resolved.direction;
        let push_text = |out: &mut Vec<Part>, text: &str| match out.last_mut() {
            Some(Part::Text(last)) => last.push_str(text),
            _ => out.push(Part::Text(text.to_owned())),
        };
        let value = |name: &str| values.iter().find(|(n, _)| *n == name).map(|(_, v)| v);
        for element in elements {
            match element {
                Element::Text(text) => push_text(out, text),
                Element::Pound => match pound {
                    Some(number) => push_text(out, &self.number(number)),
                    None => push_text(out, "#"),
                },
                Element::Argument(name) => match value(name) {
                    Some(Value::Text(text)) => push_text(out, &without_mark(direction, text)),
                    Some(Value::Number(number)) => push_text(out, &self.number(*number)),
                    Some(Value::Slot) => out.push(Part::Slot(name.clone())),
                    // A placeholder given no value is left as written.
                    None => push_text(out, &format!("{{{name}}}")),
                },
                Element::Number(name) => match value(name) {
                    Some(Value::Number(number)) => push_text(out, &self.number(*number)),
                    Some(Value::Text(text)) => push_text(out, &without_mark(direction, text)),
                    Some(Value::Slot) => out.push(Part::Slot(name.clone())),
                    None => return Err("a number was given no value"),
                },
                Element::Plural {
                    name,
                    offset,
                    ordinal,
                    options,
                } => {
                    let Some(Value::Number(number)) = value(name) else {
                        return Err("a plural was given no number");
                    };
                    let exact = options.iter().find(
                        |(selector, _)| matches!(selector, Selector::Exact(n) if n == number),
                    );
                    let form = exact.or_else(|| {
                        let category = self.category(number - offset, *ordinal, own);
                        let name = category_name(category);
                        options
                            .iter()
                            .find(|(s, _)| matches!(s, Selector::Category(c) if c == name))
                    });
                    let form = form.or_else(|| {
                        options
                            .iter()
                            .find(|(s, _)| matches!(s, Selector::Category(c) if c == "other"))
                    });
                    if let Some((_, form)) = form {
                        self.write(form, values, Some(number - offset), own, out)?;
                    }
                }
                Element::Select { name, options } => {
                    let chosen = match value(name) {
                        Some(Value::Text(text)) => text.as_str(),
                        _ => "other",
                    };
                    let form = options
                        .iter()
                        .find(|(k, _)| k == chosen)
                        .or_else(|| options.iter().find(|(k, _)| k == "other"));
                    if let Some((_, form)) = form {
                        self.write(form, values, pound, own, out)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn parts(&self, key: Key, values: &[(&str, Value)]) -> Vec<Part> {
        let (Some(template), own) = self.template(key) else {
            log::error!("No string {} in the catalogue", key.0);
            return vec![Part::Text(key.0.to_owned())];
        };
        let parsed = self.parsed(key, template);
        let Some(parsed) = parsed.as_ref() else {
            return vec![Part::Text(template.to_owned())];
        };
        let mut out = Vec::new();
        match self.write(&parsed.elements, values, None, own, &mut out) {
            Ok(()) => {}
            Err(reason) => {
                log::error!("Could not format {template:?} ({}): {reason}", key.0);
                out = vec![Part::Text(template.to_owned())];
            }
        }
        if GIVEN_AS_NAMES.contains(&key.0) {
            return out;
        }
        let direction = self.resolved.direction;
        out.into_iter()
            .map(|part| match part {
                Part::Text(text) => Part::Text(read_in(direction, text)),
                slot @ Part::Slot(_) => slot,
            })
            .collect()
    }
}

/// The strings the app gives a file, a role, or a device as its name, which a deployment, a disk, or
/// another device keeps: never given a mark ([`read_in`]), which would be kept with them.
const GIVEN_AS_NAMES: [&str; 4] = [
    "deviceLink.deviceName",
    "pastedTextFileName",
    "roles.newName",
    "security.downloadName",
];

/// The mark (U+200E or U+200F) that has `line`, which begins with none, read in `direction`, if it
/// would read the other way without one.
fn mark_for(direction: Direction, line: &str) -> Option<char> {
    use unicode_bidi::Direction as Base;
    match (direction, unicode_bidi::get_base_direction(line)) {
        (Direction::LeftToRight, Base::Rtl) => Some('\u{200E}'),
        (Direction::RightToLeft, Base::Ltr) => Some('\u{200F}'),
        // `Mixed` is a line of no strong letter, which reads the same either way.
        (Direction::LeftToRight, Base::Ltr | Base::Mixed)
        | (Direction::RightToLeft, Base::Rtl | Base::Mixed) => None,
    }
}

/// `text` with a mark, which nothing draws, before each of its lines that would read against
/// `direction`.
///
/// A line is laid out in the direction its first strong letter reads in (GPUI's, and the system's in
/// a notification or a tray's menu), which is right for what a person wrote and wrong for the app's
/// own words: an Arabic sentence that begins with "Aspen", or an English one that begins with an
/// Arabic name, would have its words drawn from the wrong side. A browser takes the direction from
/// the page's `dir` instead, as the TypeScript client sets it.
///
/// The mark is part of the string, so what the string is put into takes it out again: another string
/// of the catalogue ([`without_mark`]), a message's text ([`inside`]), and what compares it. A string
/// kept as data is given none ([`GIVEN_AS_NAMES`]).
fn read_in(direction: Direction, text: String) -> String {
    if text
        .split('\n')
        .all(|line| mark_for(direction, line).is_none())
    {
        return text;
    }
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            mark_for(direction, line)
                .into_iter()
                .chain(line.chars())
                .collect()
        })
        .collect();
    lines.join("\n")
}

/// `text` without the marks [`read_in`] gave its lines. A mark `read_in` would not have given (a
/// name that holds one of its own) stays.
fn without_mark(direction: Direction, text: &str) -> Cow<'_, str> {
    let unmarked = |line: &str| {
        let mut rest = line.chars();
        let mark = rest.next()?;
        (mark_for(direction, rest.as_str()) == Some(mark))
            .then_some(line.len() - rest.as_str().len())
    };
    if text.split('\n').all(|line| unmarked(line).is_none()) {
        return Cow::Borrowed(text);
    }
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| &line[unmarked(line).unwrap_or(0)..])
        .collect();
    Cow::Owned(lines.join("\n"))
}

/// One of the catalogue's strings as it stands inside text that is not the catalogue's (a name in a
/// message, which can be copied): without the mark that has it read as the interface does when it
/// stands alone.
pub fn inside(text: String) -> String {
    match without_mark(current().resolved.direction, &text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(unmarked) => unmarked,
    }
}

fn category_name(category: PluralCategory) -> &'static str {
    match category {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

/// The catalogue's key at `path`, for a key named by data (an action the server writes), or
/// `None` when English has no string there.
pub fn key_at(path: &str) -> Option<Key> {
    ENGLISH_TEMPLATES.with(|templates| templates.get_key_value(path).map(|(key, _)| Key(key)))
}

/// `key`'s template in the shown language with `values` in its arguments and each plural's
/// form chosen by its number. A placeholder given no value is left as written; a template that
/// cannot be formatted (a plural given no number, a translation that is not valid MessageFormat)
/// is shown as written, and the log says why.
pub fn format(key: Key, values: &[(&str, Value)]) -> String {
    let mut text = String::new();
    for part in current().parts(key, values) {
        match part {
            Part::Text(t) => text.push_str(&t),
            Part::Slot(name) => {
                text.push('{');
                text.push_str(&name);
                text.push('}');
            }
        }
    }
    text
}

/// `key`'s template written as [`format`] writes it, with each argument given [`Value::Slot`]
/// left as a [`Part::Slot`] for the caller to draw, so a translation may put it anywhere.
pub fn parts(key: Key, values: &[(&str, Value)]) -> Vec<Part> {
    current().parts(key, values)
}

/// `value` as a number in the shown locale.
pub fn number(value: impl IntoNumber) -> String {
    current().number(value.into_number())
}

/// `percent` per cent as the shown locale writes a percentage, as the TypeScript client's
/// `Intl.NumberFormat` with `style: "percent"` does: `110%` in English.
pub fn percent(percent: u32) -> String {
    current()
        .percents
        .format(&fixed_decimal::Decimal::from(percent))
        .to_string()
}

/// A piece of a list as a locale writes it: one of its items, by place, or the words between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListPart {
    Item(usize),
    Words(String),
}

/// `count` items joined as the shown locale joins a list of things (`A, B, and C` in English),
/// in pieces, so the caller draws each item as it will.
pub fn list_parts(count: usize) -> Vec<ListPart> {
    pieces_of_list(&current().lists, count)
}

/// [`list_parts`] as `tag`'s locale writes them, whatever is shown.
pub fn list_parts_in(tag: &str, count: usize) -> Vec<ListPart> {
    pieces_of_list(&list_formatter(&locale_of(tag)), count)
}

fn pieces_of_list(lists: &icu_list::ListFormatter, count: usize) -> Vec<ListPart> {
    use writeable::Writeable as _;
    let mut pieces = ListPieces::default();
    // Each item is written as its place, which the sink reads back.
    let written = lists
        .format((0..count).map(|at| at.to_string()))
        .write_to_parts(&mut pieces);
    debug_assert!(written.is_ok(), "the sink never fails");
    pieces.parts
}

/// What a list writes, split where its parts begin and end.
#[derive(Default)]
struct ListPieces {
    parts: Vec<ListPart>,
    /// Whether what is written now is an item.
    in_item: bool,
}

impl std::fmt::Write for ListPieces {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        if self.in_item {
            let at = text.parse().map_err(|_| std::fmt::Error)?;
            self.parts.push(ListPart::Item(at));
        } else if let Some(ListPart::Words(words)) = self.parts.last_mut() {
            words.push_str(text);
        } else if !text.is_empty() {
            self.parts.push(ListPart::Words(text.to_owned()));
        }
        Ok(())
    }
}

impl writeable::PartsWrite for ListPieces {
    type SubPartsWrite = Self;

    fn with_part(
        &mut self,
        part: writeable::Part,
        mut write: impl FnMut(&mut Self) -> std::fmt::Result,
    ) -> std::fmt::Result {
        let was = self.in_item;
        self.in_item = part == icu_list::parts::ELEMENT;
        let written = write(self);
        self.in_item = was;
        written
    }
}

/// How long a call lasted, in words of the shown language (`callLength.ts`): hours, minutes,
/// and seconds, each named in full and joined as a list ("1 hour and 5 minutes"), leaving out
/// parts that are zero, and seconds once it reached an hour. A call of no time at all lasted "0
/// seconds". `spec/call_length_vectors.json` holds it to the TypeScript client's.
pub fn call_length(seconds: u64) -> String {
    let shown = current();
    call_length_with(&shown.durations, &shown.lists, seconds)
}

/// [`call_length`] as `tag`'s locale writes it, whatever is shown.
pub fn call_length_in(tag: &str, seconds: u64) -> String {
    let locale = locale_of(tag);
    call_length_with(&Durations::of(&locale), &list_formatter(&locale), seconds)
}

/// A wait in whole seconds, named in full in the shown language ("5 seconds"), as the
/// TypeScript client writes how long a refused call request must wait (`Intl.NumberFormat` with
/// `unit: "second"` and `unitDisplay: "long"`).
pub fn seconds(seconds: u64) -> String {
    Durations::write(&current().durations.second, seconds)
}

fn call_length_with(units: &Durations, lists: &icu_list::ListFormatter, seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = seconds % 3600 / 60;
    let rest = seconds % 60;
    let mut parts = Vec::with_capacity(2);
    if hours > 0 {
        parts.push(Durations::write(&units.hour, hours));
    }
    if minutes > 0 {
        parts.push(Durations::write(&units.minute, minutes));
    }
    if rest > 0 && hours == 0 {
        parts.push(Durations::write(&units.second, rest));
    }
    if parts.is_empty() {
        return Durations::write(&units.second, 0);
    }
    use writeable::Writeable as _;
    lists.format(parts.iter()).write_to_string().into_owned()
}

/// The units of time a locale names in full (`Intl.NumberFormat`'s `unitDisplay: "long"`), or
/// English's where compiled data has none for it.
struct Durations {
    hour: DurationUnit,
    minute: DurationUnit,
    second: DurationUnit,
}

type DurationUnit = icu_experimental::dimension::units::categorized_formatter::CategorizedFormatter<
    icu_experimental::measure::category::Duration,
>;

impl Durations {
    fn of(locale: &Locale) -> Durations {
        use icu_experimental::measure::category::Duration;
        let unit = |unit: fn() -> icu_experimental::measure::category::CategorizedMeasureUnit<
            Duration,
        >| {
            let options = icu_experimental::dimension::units::options::UnitsFormatterOptions::from(
                icu_experimental::dimension::units::options::Width::Long,
            );
            DurationUnit::try_new_core(locale.into(), unit(), options)
                .or_else(|_| {
                    DurationUnit::try_new_core(
                        (&ENGLISH.parse::<Locale>().expect("en is a locale")).into(),
                        unit(),
                        options,
                    )
                })
                .expect("compiled data has English's units of time")
        };
        Durations {
            hour: unit(Duration::hour),
            minute: unit(Duration::minute),
            second: unit(Duration::second),
        }
    }

    fn write(unit: &DurationUnit, value: u64) -> String {
        use writeable::Writeable as _;
        unit.format_fixed_decimal(&fixed_decimal::Decimal::from(value))
            .write_to_string()
            .into_owned()
    }
}

/// A moment as the reader's clock shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    /// Milliseconds since the epoch.
    pub at_ms: i64,
    /// The reader's offset from UTC at that moment, in seconds, as their device's time zone has
    /// it then.
    pub offset_seconds: i32,
}

impl LocalTime {
    /// The reader's day, numbered from the epoch's: two moments on the same day where the
    /// reader is have the same number.
    pub fn day(self) -> i64 {
        (self.at_ms.div_euclid(1000) + i64::from(self.offset_seconds)).div_euclid(86_400)
    }

    fn fields(self) -> Option<(icu_calendar::Date<icu_calendar::Iso>, icu_time::Time)> {
        use chrono::{Datelike, Timelike};
        let local = chrono::DateTime::from_timestamp_millis(self.at_ms)?
            .with_timezone(&chrono::FixedOffset::east_opt(self.offset_seconds)?);
        let date = icu_calendar::Date::try_new_iso(
            local.year(),
            u8::try_from(local.month()).ok()?,
            u8::try_from(local.day()).ok()?,
        )
        .ok()?;
        let time = icu_time::Time::try_new(
            u8::try_from(local.hour()).ok()?,
            u8::try_from(local.minute()).ok()?,
            u8::try_from(local.second()).ok()?,
            0,
        )
        .ok()?;
        Some((date, time))
    }
}

/// A date as the shown locale writes it, as the TypeScript client's `{ dateStyle: "medium" }`
/// does: `Dec 14, 2026` in English. Empty for a moment no calendar holds.
pub fn date(at: LocalTime) -> String {
    let Some((date, _)) = at.fields() else {
        return String::new();
    };
    current().dates.format(&date).to_string()
}

/// A date as the shown locale writes it out, as the TypeScript client's `{ dateStyle: "long" }`
/// does: `December 14, 2026` in English. Empty for a moment no calendar holds.
pub fn long_date(at: LocalTime) -> String {
    let Some((date, time)) = at.fields() else {
        return String::new();
    };
    current()
        .long_dates
        .format(&icu_time::DateTime { date, time })
        .to_string()
}

/// A date and time of day as the shown locale writes them, as the TypeScript client's
/// `{ dateStyle: "medium", timeStyle: "short" }` does: `Dec 14, 2026, 3:05 PM` in English.
/// Empty for a moment no calendar holds.
pub fn date_time(at: LocalTime) -> String {
    let Some((date, time)) = at.fields() else {
        return String::new();
    };
    current()
        .date_times
        .format(&icu_time::DateTime { date, time })
        .to_string()
}

/// A day of the year and a time of day as the shown locale writes them, as the TypeScript
/// client's `{ month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }` does:
/// `Dec 14, 3:05 PM` in English. Empty for a moment no calendar holds.
pub fn month_day_time(at: LocalTime) -> String {
    let Some((date, time)) = at.fields() else {
        return String::new();
    };
    current()
        .month_day_times
        .format(&icu_time::DateTime { date, time })
        .to_string()
}

/// A time of day as the shown locale writes it, as `{ timeStyle: "short" }` does: `3:05 PM` in
/// English.
pub fn time_of_day(at: LocalTime) -> String {
    at.fields()
        .map(|(_, time)| current().times.format(&time).to_string())
        .unwrap_or_default()
}

/// An hour of the day, from 0 to 23, as the shown locale writes it, as `{ hour: "numeric" }`
/// does: `3 PM` in English, `15` in a locale reading twenty-four hours. Empty past 23.
pub fn hour(hour: u8) -> String {
    icu_time::Time::try_new(hour, 0, 0, 0)
        .map(|time| current().hours.format(&time).to_string())
        .unwrap_or_default()
}

/// A day of the week, a date, and a time of day as the shown locale writes them, as the
/// TypeScript client's `SCHEDULED_TIME_FORMAT` does: `Mon, Dec 14, 2026, 3:05 PM` in English.
/// Empty for a moment no calendar holds.
pub fn weekday_date_time(at: LocalTime) -> String {
    let Some((date, time)) = at.fields() else {
        return String::new();
    };
    current()
        .weekday_date_times
        .format(&icu_time::DateTime { date, time })
        .to_string()
}

/// A day of the week and a date written out, and a time of day, as the TypeScript client's
/// `{ dateStyle: "full", timeStyle: "short" }` does: `Monday, December 14, 2026 at 3:05 PM` in
/// English. Empty for a moment no calendar holds.
pub fn full_date_time(at: LocalTime) -> String {
    let Some((date, time)) = at.fields() else {
        return String::new();
    };
    current()
        .full_date_times
        .format(&icu_time::DateTime { date, time })
        .to_string()
}

/// One of a date field's segments, or what the shown locale writes between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DateFieldPiece {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    /// AM or PM, where the shown locale reads the clock in twelve hours.
    DayPeriod,
    Literal(String),
}

/// How the shown locale writes a date and a time of day in numbers, which a date field is
/// laid out as (React Aria's `DateField` does the same from `Intl.DateTimeFormat`'s parts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateFieldLayout {
    pub pieces: Vec<DateFieldPiece>,
    /// What the locale calls the morning's and the afternoon's halves of a twelve-hour clock;
    /// `None` for one that reads twenty-four hours.
    pub day_periods: Option<[String; 2]>,
}

/// The shown locale's [`DateFieldLayout`].
pub fn date_field_layout() -> DateFieldLayout {
    use writeable::Writeable as _;
    let shown = current();
    let write = |hour: u8| {
        let date = icu_calendar::Date::try_new_iso(2026, 11, 25).expect("a date");
        let time = icu_time::Time::try_new(hour, 38, 0, 0).expect("a time");
        let mut pieces = FieldPieces::default();
        let written = shown
            .field_date_times
            .format(&icu_time::DateTime { date, time })
            .write_to_parts(&mut pieces);
        debug_assert!(written.is_ok(), "the sink never fails");
        pieces
    };
    let (morning, afternoon) = (write(1), write(13));
    let day_periods = morning
        .day_period
        .zip(afternoon.day_period)
        .map(|(am, pm)| [am, pm]);
    DateFieldLayout {
        pieces: afternoon.pieces,
        day_periods,
    }
}

/// A date and time written in parts, read back as a date field's pieces.
#[derive(Default)]
struct FieldPieces {
    pieces: Vec<DateFieldPiece>,
    /// The outermost part being written, if any: a number's own parts (its digits) are written
    /// within its field's.
    within: Option<writeable::Part>,
    day_period: Option<String>,
}

impl std::fmt::Write for FieldPieces {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        use icu_datetime::parts;
        let piece = match self.within {
            Some(part) if part == parts::YEAR => DateFieldPiece::Year,
            Some(part) if part == parts::MONTH => DateFieldPiece::Month,
            Some(part) if part == parts::DAY => DateFieldPiece::Day,
            Some(part) if part == parts::HOUR => DateFieldPiece::Hour,
            Some(part) if part == parts::MINUTE => DateFieldPiece::Minute,
            Some(part) if part == parts::DAY_PERIOD => {
                self.day_period
                    .get_or_insert_with(String::new)
                    .push_str(text);
                DateFieldPiece::DayPeriod
            }
            // Any other part (an era) and the text between parts are written as they are.
            Some(_) | None => {
                if let Some(DateFieldPiece::Literal(words)) = self.pieces.last_mut() {
                    words.push_str(text);
                } else if !text.is_empty() {
                    self.pieces.push(DateFieldPiece::Literal(text.to_owned()));
                }
                return Ok(());
            }
        };
        if self.pieces.last() != Some(&piece) {
            self.pieces.push(piece);
        }
        Ok(())
    }
}

impl writeable::PartsWrite for FieldPieces {
    type SubPartsWrite = Self;

    fn with_part(
        &mut self,
        part: writeable::Part,
        mut write: impl FnMut(&mut Self) -> std::fmt::Result,
    ) -> std::fmt::Result {
        let was = self.within;
        self.within = Some(was.unwrap_or(part));
        let written = write(self);
        self.within = was;
        written
    }
}

/// Whether `text` reads right to left, as an HTML element with `dir="auto"` decides: by its
/// first strong character, and left to right when it has none.
pub fn reads_right_to_left(text: &str) -> bool {
    unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl
}

/// Whether any of `text` is drawn right to left: a letter of a right-to-left script, or a digit of
/// Arabic's own.
pub fn holds_right_to_left(text: &str) -> bool {
    use unicode_bidi::BidiClass::{AL, AN, R};
    text.chars()
        .any(|character| matches!(unicode_bidi::bidi_class(character), R | AL | AN))
}

#[cfg(test)]
mod tests;
