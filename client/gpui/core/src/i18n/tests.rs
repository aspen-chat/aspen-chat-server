use super::*;

#[derive(serde::Deserialize)]
struct Case {
    input: String,
    output: String,
}

#[derive(serde::Deserialize)]
struct Vectors {
    accented: Vec<Case>,
    mirrored: Vec<Case>,
}

/// The vectors write placeholders as the server does, `%{name}`; the catalogue's are `{name}`.
fn ours(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("%{") {
        out.push_str(&rest[..start]);
        rest = &rest[start + 1..];
    }
    out.push_str(rest);
    out
}

#[test]
fn pseudo_locales_pass_the_vectors_the_server_and_typescript_client_pass() {
    let vectors: Vectors = serde_json::from_str(include_str!(
        "../../../../../spec/pseudo_locale_vectors.json"
    ))
    .unwrap();
    assert!(!vectors.accented.is_empty() && !vectors.mirrored.is_empty());
    for case in &vectors.accented {
        assert_eq!(
            accented(&ours(&case.input)),
            ours(&case.output),
            "{}",
            case.input
        );
    }
    for case in &vectors.mirrored {
        assert_eq!(
            mirrored(&ours(&case.input)),
            ours(&case.output),
            "{}",
            case.input
        );
    }
}

#[test]
fn pseudo_locales_change_only_text() {
    assert_eq!(
        accented("{count, plural, one {# vote} other {# votes}} for {name}"),
        "[{count, plural, one {# ṽööţéé} other {# ṽööţééš}} ƒööŕ {name}]"
    );
    assert_eq!(
        mirrored("{count, plural, one {# vote} other {# votes}}"),
        "{count, plural, one {# \u{202e}vote\u{202c}} other {# \u{202e}votes\u{202c}}}"
    );
}

#[test]
fn parses_quoting_as_intl_messageformat_does() {
    let text = |source: &str| {
        let parsed = icu::parse(source).unwrap();
        let mut out = Vec::new();
        current()
            .write(&parsed.elements, &[], None, true, &mut out)
            .unwrap();
        out
    };
    assert_eq!(text("it''s"), vec![Part::Text("it's".into())]);
    assert_eq!(text("don't"), vec![Part::Text("don't".into())]);
    assert_eq!(
        text("'{name}' is literal"),
        vec![Part::Text("{name} is literal".into())]
    );
    assert_eq!(
        text("<token> stays"),
        vec![Part::Text("<token> stays".into())]
    );
    assert!(icu::parse("{unclosed").is_err());
    assert!(icu::parse("{n, plural, one {x}}").is_err(), "no other form");
}

#[test]
fn formats_plurals_numbers_and_arguments() {
    show(resolve("en", &[]));
    let template = "{count, plural, =0 {none} one {# vote} other {# votes}} by {name}";
    let parsed = icu::parse(template).unwrap();
    let write = |count: f64| {
        let mut out = Vec::new();
        current()
            .write(
                &parsed.elements,
                &[
                    ("count", Value::Number(count)),
                    ("name", Value::text("Ada")),
                ],
                None,
                true,
                &mut out,
            )
            .unwrap();
        out
    };
    assert_eq!(write(0.0), vec![Part::Text("none by Ada".into())]);
    assert_eq!(write(1.0), vec![Part::Text("1 vote by Ada".into())]);
    assert_eq!(write(1234.0), vec![Part::Text("1,234 votes by Ada".into())]);
    assert_eq!(number(1_234_567), "1,234,567");
}

#[test]
fn slots_are_left_for_the_caller() {
    show(resolve("en", &[]));
    let parsed = icu::parse("{who} reacted").unwrap();
    let mut out = Vec::new();
    current()
        .write(
            &parsed.elements,
            &[("who", Value::Slot)],
            None,
            true,
            &mut out,
        )
        .unwrap();
    assert_eq!(
        out,
        vec![Part::Slot("who".into()), Part::Text(" reacted".into())]
    );
}

#[test]
fn every_catalogue_string_parses_and_every_translation_keeps_englishs_arguments() {
    let english = flatten(CATALOGUES[0].1);
    assert!(english.len() > 1000, "the catalogue is read");
    for (key, template) in &english {
        icu::parse(template).unwrap_or_else(|e| panic!("{key}: {e:?}"));
    }
    for (tag, json) in &CATALOGUES[1..] {
        for (key, template) in flatten(json) {
            let Some(original) = english.get(key) else {
                panic!("{tag}: {key} is not in English");
            };
            let mut ours = Vec::new();
            icu::arguments(&icu::parse(&template).unwrap().elements, &mut ours);
            let mut theirs = Vec::new();
            icu::arguments(&icu::parse(original).unwrap().elements, &mut theirs);
            ours.sort();
            theirs.sort();
            assert_eq!(ours, theirs, "{tag}: {key}");
        }
    }
}

#[test]
fn resolves_languages_as_the_typescript_client_does() {
    let platform = |tags: &[&str]| tags.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
    let r = resolve(AUTOMATIC, &platform(&["en-GB", "es"]));
    assert_eq!((r.language, r.locale.as_str()), ("en", "en-GB"));
    assert_eq!(r.languages, vec!["en-GB".to_owned(), "en".to_owned()]);
    let r = resolve(AUTOMATIC, &platform(&["es-MX"]));
    assert_eq!((r.language, r.locale.as_str()), ("es", "es-MX"));
    let r = resolve(AUTOMATIC, &platform(&["fr"]));
    assert_eq!(r.language, "en");
    let r = resolve(MIRRORED, &platform(&["en-US"]));
    assert_eq!(
        (r.language, r.locale.as_str(), r.direction),
        (MIRRORED, MIRRORED, Direction::RightToLeft)
    );
    // A pseudo-locale is only matched whole.
    let r = resolve(AUTOMATIC, &platform(&["ar"]));
    assert_eq!(r.language, "en");
}

#[test]
fn generated_accessors_read_the_shown_catalogue() {
    show(resolve(ACCENTED, &[]));
    let accented_text = format(Key("auth.signIn.title"), &[]);
    show(resolve("en", &[]));
    let english_text = format(Key("auth.signIn.title"), &[]);
    if !english_text.starts_with("auth.") {
        assert_eq!(accented_text, accented(&english_text));
    }
}

#[test]
fn text_reads_the_way_its_first_strong_character_does() {
    assert!(reads_right_to_left("مرحبا بكم (53)"));
    assert!(reads_right_to_left("(53) שלום"));
    assert!(!reads_right_to_left("Hello مرحبا"));
    assert!(!reads_right_to_left("你好"));
    assert!(!reads_right_to_left("(53) 👍"));
}

/// The app's own words are laid out the way the interface reads, whatever word they begin with:
/// each line's first strong letter, which text is laid out by, reads that way or is a mark that
/// does, and a line that already reads that way is given none.
#[test]
fn the_apps_words_read_the_way_the_interface_does() {
    let zoom = key_at("settings.hints.zoomKeys").unwrap();
    let speaking = key_at("voice.speaking").unwrap();
    show(resolve(MIRRORED, &[]));
    assert!(format(zoom, &[("key", Value::text("Ctrl"))]).starts_with("\u{200F}Ctrl"));
    ENGLISH_TEMPLATES.with(|templates| {
        for key in templates.keys().copied() {
            if GIVEN_AS_NAMES.contains(&key) {
                continue;
            }
            let written = format(Key(key), &[]);
            for line in written.split('\n') {
                assert_ne!(
                    unicode_bidi::get_base_direction(line),
                    unicode_bidi::Direction::Ltr,
                    "{key} runs left to right: {line:?}"
                );
            }
        }
    });
    show(resolve(ENGLISH, &[]));
    let said = |name: &str| format(speaking, &[("name", Value::text(name))]);
    assert_eq!(said("Kate"), "Kate is speaking");
    assert_eq!(said("محمد"), "\u{200E}محمد is speaking");
    assert_eq!(
        parts(speaking, &[("name", Value::Slot)]),
        [Part::Slot("name".into()), Part::Text(" is speaking".into())]
    );
}

/// A string given a mark leaves it behind where it is put into another, and one kept as a name
/// never had one.
#[test]
fn a_mark_stays_out_of_what_a_string_becomes_part_of() {
    let zoom = key_at("settings.hints.zoomKeys").unwrap();
    let speaking = key_at("voice.speaking").unwrap();
    let is_mark = |c: char| matches!(c, '\u{200E}' | '\u{200F}');
    for (language, word) in [(MIRRORED, "Ctrl"), (ENGLISH, "محمد")] {
        show(resolve(language, &[]));
        let marked = format(zoom, &[("key", Value::text(word))]);
        assert!(marked.starts_with(is_mark), "{marked:?}");
        let whole = format(speaking, &[("name", Value::text(marked.clone()))]);
        assert!(whole.starts_with(is_mark));
        assert!(!whole[3..].contains(is_mark), "{whole:?}");
        assert_eq!(inside(marked.clone()), marked[3..]);
        // One a person wrote in their own name is theirs.
        for own in ["\u{200F}محمد", "\u{200E}Kate", "Kate"] {
            assert_eq!(inside(own.to_owned()), own);
        }
        for key in GIVEN_AS_NAMES {
            let key = key_at(key).unwrap_or_else(|| panic!("English has no {key}"));
            let name = format(
                key,
                &[("app", Value::text("Aspen")), ("system", Value::text(word))],
            );
            assert!(!name.contains(is_mark), "{name:?}");
        }
    }
    show(resolve(ENGLISH, &[]));
    let file_name = regex::Regex::new(r"^[\w-]+\.[a-z]{2,4}$").unwrap();
    ENGLISH_TEMPLATES.with(|templates| {
        for (key, _) in templates
            .iter()
            .filter(|(_, text)| file_name.is_match(text))
        {
            assert!(
                GIVEN_AS_NAMES.contains(key),
                "{key} is a file's name, which GIVEN_AS_NAMES does not list"
            );
        }
    });
}

#[test]
fn times_are_written_as_the_shown_locale_writes_them() {
    // 2026-12-14T23:05:00Z, read five hours behind UTC.
    let at = LocalTime {
        at_ms: 1_797_289_500_000,
        offset_seconds: -5 * 3600,
    };
    show(resolve(ENGLISH, &[]));
    assert_eq!(date(at), "Dec 14, 2026");
    assert_eq!(date_time(at), "Dec 14, 2026, 6:05\u{202f}PM");
    assert_eq!(time_of_day(at), "6:05\u{202f}PM");
    assert_eq!(month_day_time(at), "Dec 14, 6:05\u{202f}PM");
    show(resolve("es", &[]));
    assert_eq!(time_of_day(at), "18:05");
    assert_eq!(month_day_time(at), "14 dic, 18:05");
    show(resolve(ENGLISH, &[]));
}

#[test]
fn hours_are_written_as_the_shown_locale_writes_them() {
    show(resolve(ENGLISH, &[]));
    assert_eq!(hour(0), "12\u{202f}AM");
    assert_eq!(hour(15), "3\u{202f}PM");
    assert_eq!(hour(24), "");
    show(resolve("es", &[]));
    assert_eq!(hour(15), "15");
    show(resolve(ENGLISH, &[]));
}

#[test]
fn scheduled_times_are_written_with_their_weekday() {
    let at = LocalTime {
        at_ms: 1_797_289_500_000,
        offset_seconds: -5 * 3600,
    };
    show(resolve(ENGLISH, &[]));
    assert_eq!(weekday_date_time(at), "Mon, Dec 14, 2026, 6:05\u{202f}PM");
}

#[test]
fn a_cards_time_is_written_out_with_its_weekday() {
    let at = LocalTime {
        at_ms: 1_797_289_500_000,
        offset_seconds: -5 * 3600,
    };
    show(resolve(ENGLISH, &[]));
    assert_eq!(
        full_date_time(at),
        "Monday, December 14, 2026 at 6:05\u{202f}PM"
    );
}

#[test]
fn a_documents_date_is_written_out() {
    // 2026-12-15T02:05:00Z, still the 14th five hours behind UTC.
    let at = LocalTime {
        at_ms: 1_797_300_300_000,
        offset_seconds: -5 * 3600,
    };
    show(resolve(ENGLISH, &[]));
    assert_eq!(long_date(at), "December 14, 2026");
    show(resolve("es", &[]));
    assert_eq!(long_date(at), "14 de diciembre de 2026");
    show(resolve(ENGLISH, &[]));
}

#[test]
fn a_percentage_is_written_as_the_locale_writes_one() {
    show(resolve(ENGLISH, &[]));
    assert_eq!(percent(110), "110%");
    show(resolve("es", &[]));
    assert_eq!(percent(110), "110\u{a0}%");
    show(resolve(ENGLISH, &[]));
}

#[test]
fn a_date_field_is_laid_out_as_the_locale_writes_a_date() {
    use DateFieldPiece::{Day, DayPeriod, Hour, Literal, Minute, Month, Year};
    show(resolve(ENGLISH, &["en-US".to_owned()]));
    let english = date_field_layout();
    assert_eq!(
        english.pieces,
        vec![
            Month,
            Literal("/".to_owned()),
            Day,
            Literal("/".to_owned()),
            Year,
            Literal(", ".to_owned()),
            Hour,
            Literal(":".to_owned()),
            Minute,
            Literal("\u{202f}".to_owned()),
            DayPeriod,
        ]
    );
    assert_eq!(
        english.day_periods,
        Some(["AM".to_owned(), "PM".to_owned()])
    );
    show(resolve("es", &[]));
    let spanish = date_field_layout();
    assert_eq!(spanish.day_periods, None);
    assert_eq!(spanish.pieces[0], Day);
    show(resolve(ENGLISH, &[]));
}

#[test]
fn emoji_are_named_in_the_language_chosen() {
    assert_eq!(resolve("es", &[]).emoji.tag(), "es");
    assert_eq!(resolve(AUTOMATIC, &["ja-JP".to_owned()]).emoji.tag(), "ja");
    assert_eq!(resolve(ACCENTED, &[]).emoji.tag(), "en");
}

#[test]
fn a_day_is_the_readers_own() {
    let utc = |at_ms| LocalTime {
        at_ms,
        offset_seconds: 0,
    };
    // 23:05 UTC is the next day an hour east of it.
    let at = 1_797_289_500_000;
    let east = LocalTime {
        at_ms: at,
        offset_seconds: 3600,
    };
    assert_eq!(east.day(), utc(at).day() + 1);
    assert_eq!(utc(at).day(), utc(at - 23 * 3_600_000).day());
}

#[test]
fn a_calls_length_passes_the_vectors_the_typescript_client_passes() {
    let spec: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../spec/call_length_vectors.json")).unwrap();
    let vectors = spec["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for vector in vectors {
        let locale = vector["locale"].as_str().unwrap();
        let seconds = vector["seconds"].as_u64().unwrap();
        assert_eq!(
            call_length_in(locale, seconds),
            vector["text"].as_str().unwrap(),
            "{}",
            vector["name"]
        );
    }
}

#[test]
fn a_calls_length_is_written_in_the_shown_language() {
    show(resolve("es", &[]));
    assert_eq!(call_length(125), "2 minutos y 5 segundos");
    // A pseudo-locale writes English's units, as it writes English's plurals.
    show(resolve(ACCENTED, &[]));
    assert_eq!(call_length(3600), "1 hour");
    show(resolve(ENGLISH, &[]));
}

#[test]
fn a_wait_is_written_in_whole_seconds_in_the_shown_language() {
    show(resolve("es", &[]));
    assert_eq!(seconds(90), "90 segundos");
    show(resolve(ENGLISH, &[]));
    assert_eq!(seconds(1), "1 second");
    assert_eq!(seconds(90), "90 seconds");
}

#[test]
fn a_size_passes_the_vectors_the_typescript_client_passes() {
    let spec: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../spec/size_vectors.json")).unwrap();
    let vectors = spec["vectors"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for vector in vectors {
        let locale = vector["locale"].as_str().unwrap();
        let language = if languages().contains(&locale) {
            locale
        } else {
            locale.split('-').next().unwrap()
        };
        show(resolve(language, &[locale.to_owned()]));
        let bytes = vector["bytes"].as_u64().unwrap();
        assert_eq!(
            figures::size(bytes),
            vector["written"].as_str().unwrap(),
            "{locale} {bytes}"
        );
    }
    show(resolve(ENGLISH, &[]));
}

/// The languages whose locales write `figures::size`'s units as it does, `B` close up and `kB`,
/// `MB`, `GB`, and `TB` after a space, as CLDR's narrow byte and short kilobyte and on have them.
const SIZE_UNIT_LANGUAGES: &[&str] = &["en", "es"];

#[test]
fn every_language_writes_sizes_in_the_units_size_writes() {
    for language in languages() {
        if [ACCENTED, MIRRORED].contains(&language) {
            continue;
        }
        let primary = language.split('-').next().unwrap();
        assert!(
            SIZE_UNIT_LANGUAGES.contains(&primary),
            "{language}: check how CLDR writes its sizes, and teach figures::size its units"
        );
    }
}
