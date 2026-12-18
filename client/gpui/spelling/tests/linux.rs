//! The system's Enchant and Hunspell, loaded as the app loads them, on dictionaries of a few words
//! (`tests/fixtures/dictionaries`), one of them in Latin-1 and one in KOI8-R. A machine without a
//! library skips the tests that need it, but CI, which installs both, fails.

#![cfg(target_os = "linux")]

use aspen_client_core::spelling::{Chosen, Passage, words};
use aspen_client_spelling::linux::Setup;
use aspen_client_spelling::{Answer, Checker, Engine, Found, Opened, Refusal, Speller, open};
use futures::StreamExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use url::Url;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dictionaries")
}

/// The system's libraries, its dictionaries left out, with learned words in `kept`.
fn setup(kept: &Path) -> Setup {
    Setup {
        folders: Vec::new(),
        ..Setup::of_the_system(kept.join("learned"))
    }
}

/// Held by each test that opens Hunspell: before 1.7.2 its table of capitals is one for the whole
/// process, counted and freed with no lock, which the app's one thread never minds.
fn one_thread() -> MutexGuard<'static, ()> {
    static HELD: Mutex<()> = Mutex::new(());
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn hunspell_only(kept: &Path) -> Setup {
    Setup {
        enchant: Vec::new(),
        folders: vec![fixtures()],
        ..setup(kept)
    }
}

fn languages(tags: &[&str]) -> Vec<String> {
    tags.iter().map(|tag| (*tag).to_owned()).collect()
}

fn file_url(path: &Path) -> String {
    Url::from_file_path(path).unwrap().into()
}

/// What `opened` answers, or `None` to skip the test where the machine has no such library.
fn or_skip(opened: Option<Opened>, library: &str) -> Option<Opened> {
    if opened.is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "{library} is not installed, and CI installs it"
        );
        eprintln!("skipped: {library} is not installed");
    }
    opened
}

fn misspelled(engine: &mut dyn Engine, text: &str) -> Vec<String> {
    let passage = Passage {
        text: text.to_owned(),
        words: words(text, &[]),
    };
    let wrong = engine.wrong(&passage);
    assert_eq!(wrong.len(), passage.words.len());
    passage
        .written()
        .zip(wrong)
        .filter(|(_, wrong)| *wrong)
        .map(|(word, _)| word.to_owned())
        .collect()
}

fn guesses(engine: &mut dyn Engine, word: &str) -> Vec<String> {
    engine.guesses(&Passage::of_word(word, 0..word.len()))
}

#[test]
fn hunspell_checks_the_readers_languages_in_their_own_encodings() {
    let _one_thread = one_thread();
    let kept = tempfile::tempdir().unwrap();
    let opened = open(
        &hunspell_only(kept.path()),
        &Chosen::System,
        &languages(&["en", "de-AT", "ru"]),
    )
    .unwrap();
    let Some(Opened { mut engine, found }) = or_skip(opened, "Hunspell") else {
        return;
    };
    assert_eq!(found.checker, Checker::Hunspell);
    assert_eq!(found.dictionaries, ["en_US", "de_DE", "ru_RU"]);
    let library = found.library.expect("where it was loaded from is told");
    assert!(
        library.is_absolute() && library.is_file(),
        "{}",
        library.display()
    );

    let engine = engine.as_mut();
    let none: [&str; 0] = [];
    for right in [
        "Hello world, the quick brown foxes",
        "hallo scho\u{308}n Welt",
        "hallo schön straße",
        "привет мир",
        "don't don\u{2019}t",
        // No dictionary is of these scripts, so nothing is said of them.
        "日本語のテキスト שלום สวัสดี",
        "gar\u{AD}den gardens",
    ] {
        assert_eq!(misspelled(engine, right), none, "{right}");
    }
    assert_eq!(
        misspelled(engine, "definately 日本語 shön превет"),
        ["definately", "shön", "превет"]
    );
    assert!(guesses(engine, "definately").contains(&"definitely".to_owned()));
    assert!(guesses(engine, "shön").contains(&"schön".to_owned()));
    assert!(guesses(engine, "привед").contains(&"привет".to_owned()));
    // The reader's apostrophe is kept.
    assert!(guesses(engine, "dont\u{2019}t").contains(&"don\u{2019}t".to_owned()));
}

#[test]
fn a_word_taught_to_hunspell_is_right_in_the_next_run_too() {
    let _one_thread = one_thread();
    let kept = tempfile::tempdir().unwrap();
    let setup = Setup {
        learned: kept.path().join("aspen/learned"),
        ..hunspell_only(kept.path())
    };
    let system = || open(&setup, &Chosen::System, &languages(&["en"])).unwrap();
    let Some(mut opened) = or_skip(system(), "Hunspell") else {
        return;
    };
    assert_eq!(misspelled(opened.engine.as_mut(), "wurld"), ["wurld"]);
    opened.engine.learn("wurld");
    opened.engine.learn("wurld");
    for mut opened in [opened, system().unwrap()] {
        let none: [&str; 0] = [];
        assert_eq!(misspelled(opened.engine.as_mut(), "wurld Wurld"), none);
        assert_eq!(misspelled(opened.engine.as_mut(), "wurlds"), ["wurlds"]);
    }
    assert_eq!(std::fs::read_to_string(&setup.learned).unwrap(), "wurld\n");
}

#[test]
fn a_chosen_folder_is_read_whole_and_refused_where_it_holds_no_dictionary() {
    let _one_thread = one_thread();
    let kept = tempfile::tempdir().unwrap();
    let setup = Setup {
        folders: Vec::new(),
        ..hunspell_only(kept.path())
    };
    let choose = |folder: &Path, reader: &[&str]| {
        open(
            &setup,
            &Chosen::Dictionaries(file_url(folder)),
            &languages(reader),
        )
    };
    let opened = match choose(&fixtures(), &["ru"]) {
        Err(Refusal::NoHunspell) => None,
        opened => opened.unwrap(),
    };
    let Some(opened) = or_skip(opened, "Hunspell") else {
        return;
    };
    assert_eq!(opened.found.folder, Some(fixtures()));
    // The reader's own first, and not the hyphenation patterns.
    assert_eq!(opened.found.dictionaries, ["ru_RU", "de_DE", "en_US"]);

    let empty = kept.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    std::fs::write(empty.join("en_US.dic"), "1\nword\n").unwrap();
    assert_eq!(
        choose(&empty, &["en"]).err(),
        Some(Refusal::NoDictionaries),
        "a .dic with no .aff"
    );
    assert_eq!(
        choose(&kept.path().join("gone"), &["en"]).err(),
        Some(Refusal::Gone)
    );

    let collection = kept.path().join("collection");
    std::fs::create_dir(&collection).unwrap();
    for region in ["AT", "BE", "CH", "DE", "IT", "LI", "LU", "FR", "PL"] {
        for part in ["aff", "dic"] {
            std::fs::copy(
                fixtures().join(format!("de_DE.{part}")),
                collection.join(format!("de_{region}.{part}")),
            )
            .unwrap();
        }
    }
    let opened = choose(&collection, &["de-CH", "en"]).unwrap().unwrap();
    assert_eq!(opened.found.dictionaries, ["de_CH"]);
    assert_eq!(
        choose(&collection, &["en"]).err(),
        Some(Refusal::NoneOfLanguages)
    );

    let without = Setup {
        hunspell: vec!["libaspen-has-no-such-library.so.0".into()],
        ..setup.clone()
    };
    assert_eq!(
        open(
            &without,
            &Chosen::Dictionaries(file_url(&fixtures())),
            &languages(&["en"])
        )
        .err(),
        Some(Refusal::NoHunspell)
    );
}

#[test]
fn a_chosen_file_that_is_no_spell_checker_is_refused() {
    let _one_thread = one_thread();
    let kept = tempfile::tempdir().unwrap();
    let setup = setup(kept.path());
    let choose = |file: &Path| {
        open(
            &setup,
            &Chosen::Library(file_url(file)),
            &languages(&["en"]),
        )
        .err()
    };
    let text = kept.path().join("notes.so");
    std::fs::write(&text, "not a library").unwrap();
    // For the linker's reason, whose words are the C library's and in the system's language.
    let Some(Refusal::Unloadable(why)) = choose(&text) else {
        panic!("a text file is no library");
    };
    assert!(
        !why.contains("notes.so") && !why.contains("dlopen"),
        "{why:?}"
    );
    assert_eq!(choose(&kept.path().join("gone.so")), Some(Refusal::Gone));
    assert_eq!(choose(kept.path()), Some(Refusal::Gone), "a folder");
    // Every Linux process has the C library, which is a library and no spell checker.
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    let libc = maps
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .find(|path| path.contains("/libc.so") || path.contains("/ld-musl"))
        .expect("the C library is loaded");
    assert_eq!(choose(Path::new(libc)), Some(Refusal::NotChecker));
    assert_eq!(
        open(
            &setup,
            &Chosen::Library("https://example.org/lib.so".to_owned()),
            &[]
        )
        .err(),
        Some(Refusal::Gone)
    );
}

#[test]
fn a_machine_with_no_library_has_no_checker() {
    let kept = tempfile::tempdir().unwrap();
    let setup = Setup {
        enchant: vec!["libaspen-has-no-such-library.so.2".into()],
        hunspell: Vec::new(),
        ..setup(kept.path())
    };
    assert!(
        open(&setup, &Chosen::System, &languages(&["en"]))
            .unwrap()
            .is_none()
    );
}

/// Enchant keeps the reader's word list and reads its dictionaries where its environment says, so
/// it is tested in a process of its own, with that environment.
#[test]
fn enchant_checks_learns_and_says_where_it_has_no_dictionary() {
    let kept = tempfile::tempdir().unwrap();
    if or_skip(
        open(&setup(kept.path()), &Chosen::System, &[]).unwrap(),
        "Enchant",
    )
    .is_none()
    {
        return;
    }
    for (child, dictionaries) in [
        ("enchant_with_dictionaries", true),
        ("enchant_without_dictionaries", false),
    ] {
        let config = kept.path().join(child);
        std::fs::create_dir(&config).unwrap();
        if dictionaries {
            std::os::unix::fs::symlink(fixtures(), config.join("hunspell")).unwrap();
        }
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", child, "--ignored", "--nocapture"])
            .env("ENCHANT_CONFIG_DIR", &config)
            .env("XDG_DATA_HOME", kept.path())
            .env("XDG_DATA_DIRS", kept.path())
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && said.contains("1 passed"),
            "{child}: {said}\n{}",
            String::from_utf8_lossy(&ran.stderr)
        );
    }
}

fn enchant(reader: &[&str]) -> Opened {
    let kept = PathBuf::from(std::env::var_os("ENCHANT_CONFIG_DIR").unwrap());
    let setup = Setup {
        hunspell: Vec::new(),
        ..setup(&kept)
    };
    open(&setup, &Chosen::System, &languages(reader))
        .unwrap()
        .expect("Enchant is here")
}

#[test]
#[ignore = "run by enchant_checks_learns_and_says_where_it_has_no_dictionary"]
fn enchant_with_dictionaries() {
    let Opened { mut engine, found } = enchant(&["en", "de"]);
    assert!(
        matches!(&found.checker, Checker::Enchant { version } if version.starts_with("2.")),
        "{found:?}"
    );
    assert_eq!(found.dictionaries, ["en_US", "de_DE"]);
    assert!(found.library.is_some_and(|library| library.is_file()));
    let engine = engine.as_mut();
    assert_eq!(
        misspelled(engine, "Hello wurld 日本語 schön shön don\u{2019}t привет"),
        ["wurld", "shön"]
    );
    assert!(guesses(engine, "wurld").contains(&"world".to_owned()));
    engine.learn("wurld");
    let mut again = enchant(&["en"]).engine;
    let none: [&str; 0] = [];
    assert_eq!(misspelled(again.as_mut(), "wurld"), none);
}

#[test]
#[ignore = "run by enchant_checks_learns_and_says_where_it_has_no_dictionary"]
fn enchant_without_dictionaries() {
    // Manx, since Enchant also reads the machine's own dictionaries, and Debian's comes with one of
    // English.
    let Opened { mut engine, found } = enchant(&["gv"]);
    assert!(matches!(found.checker, Checker::Enchant { .. }));
    assert!(found.dictionaries.is_empty(), "{found:?}");
    let none: [&str; 0] = [];
    assert_eq!(misspelled(engine.as_mut(), "wurld"), none);
    assert_eq!(guesses(engine.as_mut(), "wurld"), none);
}

fn next(answers: &mut futures::channel::mpsc::UnboundedReceiver<Answer>) -> Answer {
    futures::executor::block_on(answers.next()).expect("the thread answers")
}

fn opened(answer: Answer) -> (Option<Found>, Option<Refusal>, u64) {
    let Answer::Opened {
        found,
        refused,
        epoch,
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    (found, refused, epoch)
}

#[test]
fn the_checkers_thread_keeps_the_one_in_use_where_a_new_choice_is_refused() {
    let _one_thread = one_thread();
    let kept = tempfile::tempdir().unwrap();
    let setup = hunspell_only(kept.path());
    if or_skip(open(&setup, &Chosen::System, &[]).unwrap(), "Hunspell").is_none() {
        return;
    }
    let (sender, mut answers) = futures::channel::mpsc::unbounded();
    let speller = Speller::start(setup, sender).unwrap();
    let gone = || Chosen::Dictionaries(file_url(&kept.path().join("gone")));

    // A choice of an earlier run whose folder is gone falls back to the system's.
    speller.open(gone(), languages(&["en"]), true);
    let (found, refused, first) = opened(next(&mut answers));
    assert_eq!(found.unwrap().dictionaries, ["en_US"]);
    assert_eq!(refused, Some(Refusal::Gone));

    speller.open(Chosen::System, languages(&["de"]), false);
    let (in_use, refused, second) = opened(next(&mut answers));
    assert_eq!((refused, second), (None, first + 1));
    assert_eq!(in_use.as_ref().unwrap().dictionaries, ["de_DE"]);

    speller.open(gone(), languages(&["en"]), false);
    assert_eq!(
        opened(next(&mut answers)),
        (in_use, Some(Refusal::Gone), second)
    );

    let passage = Passage::of_word("shön", 0.."shön".len());
    speller.check(passage.clone());
    let Answer::Checked {
        passage: of,
        wrong,
        epoch,
    } = next(&mut answers)
    else {
        panic!("not an answer to the check")
    };
    assert_eq!((of, wrong, epoch), (passage.clone(), vec![true], second));
    let guesses = futures::executor::block_on(speller.guesses(passage.clone())).unwrap();
    assert!(guesses.contains(&"schön".to_owned()), "{guesses:?}");
    speller.learn("shön".to_owned());
    speller.check(passage);
    assert!(matches!(next(&mut answers), Answer::Checked { wrong, .. } if wrong == [false]));

    // Let go of, the thread ends, its checker closed.
    drop(speller);
    assert!(futures::executor::block_on(answers.next()).is_none());
}
