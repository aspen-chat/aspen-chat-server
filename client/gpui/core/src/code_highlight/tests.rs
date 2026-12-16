use super::*;
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../spec/code_highlight_vectors.json"
    ))
    .unwrap()
}

fn token_named(name: &str) -> CodeToken {
    match name {
        "keyword" => CodeToken::Keyword,
        "string" => CodeToken::String,
        "comment" => CodeToken::Comment,
        "number" => CodeToken::Number,
        "type" => CodeToken::Type,
        "attr" => CodeToken::Attr,
        other => panic!("no colour {other}"),
    }
}

#[test]
fn the_cap_is_the_typescript_clients() {
    let vectors = vectors();
    assert_eq!(vectors["maxHighlightLength"], MAX_HIGHLIGHT_LENGTH);
    for case in vectors["lengths"].as_array().unwrap() {
        let code = case["unit"]
            .as_str()
            .unwrap()
            .repeat(case["count"].as_u64().unwrap() as usize);
        assert_eq!(
            highlighted(&code, Some("rust")),
            case["highlighted"].as_bool().unwrap(),
            "{case}"
        );
        assert_eq!(
            highlight(&code, Some("rust")).is_some(),
            case["highlighted"].as_bool().unwrap(),
            "{case}"
        );
    }
}

#[test]
fn the_languages_are_those_listed_and_each_has_a_grammar() {
    let vectors = vectors();
    let listed: Vec<&str> = vectors["highlighted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    let names: Vec<&str> = LANGUAGES
        .iter()
        .flat_map(|(_, names)| names.iter().copied())
        .collect();
    assert_eq!(names, listed);
    for (grammar, _) in LANGUAGES {
        assert!(
            SYNTAXES.find_syntax_by_name(grammar).is_some(),
            "no grammar {grammar}"
        );
    }
    for name in listed {
        assert!(knows(name) && knows(&name.to_uppercase()), "{name}");
        assert!(highlight("x", Some(name)).is_some(), "{name}");
    }
    for name in vectors["plain"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert!(!knows(name), "{name}");
        assert_eq!(highlight("x", Some(name)), None, "{name}");
    }
    assert_eq!(highlight("let x = 1;", None), None, "nothing is guessed");
}

#[test]
fn tokens_take_the_typescript_clients_colours() {
    let mut failures = Vec::new();
    for case in vectors()["cases"].as_array().unwrap() {
        let (language, code) = (
            case["language"].as_str().unwrap(),
            case["code"].as_str().unwrap(),
        );
        let tokens = highlight(code, Some(language)).unwrap();
        let colour_at = |at: usize| {
            tokens
                .iter()
                .find(|(range, _)| range.contains(&at))
                .map(|(_, token)| *token)
        };
        for expected in case["tokens"].as_array().unwrap() {
            let (text, colour) = (
                expected[0].as_str().unwrap(),
                token_named(expected[1].as_str().unwrap()),
            );
            assert_eq!(code.matches(text).count(), 1, "{text:?} once in {code:?}");
            let start = code.find(text).unwrap();
            let found: Vec<_> = (start..start + text.len())
                .filter(|at| code.is_char_boundary(*at))
                .map(colour_at)
                .collect();
            if found.iter().any(|token| *token != Some(colour)) {
                failures.push(format!("{language}: {text:?} is {found:?}, not {colour:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
