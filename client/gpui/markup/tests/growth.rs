//! Reading a message takes time in step with its length, whatever it holds: it is read on the
//! thread that draws the window.
//!
//! Each shape here is many starts whose end is far away or never comes, or much that is told apart
//! only by what is around it. A reader that looks again for each takes sixteen times as long over
//! four times the text: a tenth of a second and more for the longest message.

use std::hint::black_box;
use std::time::{Duration, Instant};

/// The longest message a deployment takes by default (`message_chars` in `aspen_wire::limits`).
const LENGTH: usize = 10_000;

/// How many times as long a message of [`LENGTH`] may take to read as one of a quarter of it.
/// Time in step with length is 4 and with its square 16.
const MOST: f64 = 9.0;

/// How often a message is timed before it is found slow. The least time of each length counts, so
/// work that other programs did meanwhile only asks for another try.
const TRIES: usize = 12;

/// `pattern` written as often as fits in `length` characters.
fn fill(pattern: &str, length: usize) -> String {
    pattern.repeat(length / pattern.chars().count())
}

fn time(content: &str) -> Duration {
    let start = Instant::now();
    black_box(aspen_client_markup::parse(black_box(content)));
    start.elapsed()
}

/// How many times as long the whole of `shape` takes to read as a quarter of it, or the first answer
/// within [`MOST`].
fn growth(shape: impl Fn(usize) -> String) -> f64 {
    let (whole, quarter) = (shape(LENGTH), shape(LENGTH / 4));
    let (mut of_whole, mut of_quarter) = (Duration::MAX, Duration::MAX);
    let mut growth = f64::MAX;
    for _ in 0..TRIES {
        of_whole = of_whole.min(time(&whole));
        of_quarter = of_quarter.min(time(&quarter));
        growth = of_whole.as_secs_f64() / of_quarter.as_secs_f64();
        if growth <= MOST {
            break;
        }
    }
    growth
}

#[test]
fn reading_time_grows_with_length_and_not_its_square() {
    // A pattern over and over.
    let repeated = [
        // Tags, code, titles, and spoilers that nothing ends.
        "|-<!--",
        "\"<?",
        "\"<!A",
        "\"<![CDATA[",
        "``\\",
        "[a](b (",
        ">!<a>",
        ">!`",
        // Attention that closes nothing before it.
        "a~~~~",
        "*a **b",
        // Addresses that start in one refused for its `_`, and ones that punctuation may end.
        "www.a_",
        "_www.",
        "www.a",
        "www.a.",
        // Many links, label starts, and references in order.
        "[a](b)**",
        "![",
        "[a][",
        // Footnote definitions nested in one another, alone and in lists.
        "[^a]: ",
        "- - [^a]: ",
        // Code with no closing fence, in one list item after another.
        "- ```\n",
    ];
    // One pattern for the first half and another for the second.
    let halves = [
        ("<!--", "\n"),
        ("[", "]"),
        ("[", "[a](b)"),
        ("[a](b (", "[a](b)"),
        ("**a ", "a* "),
        // Attention nested as deep as the text is long.
        ("*a>", "*a"),
        // Lines read against each of the containers open before them.
        ("[^a]: ", "\n"),
        ("[^a]: ", "a~~"),
        // Code with no closing fence and an empty line for each character.
        ("`", "\n"),
        ("~", "\n"),
    ];
    let mut slow = Vec::new();
    let mut check = |name: String, shape: &dyn Fn(usize) -> String| {
        let growth = growth(shape);
        if growth > MOST {
            slow.push(format!("{name}: {growth:.1}"));
        }
    };
    for pattern in repeated {
        check(format!("{pattern:?} repeated"), &|length| {
            fill(pattern, length)
        });
    }
    for (first, second) in halves {
        check(format!("{first:?}s and then {second:?}s"), &|length| {
            fill(first, length / 2) + &fill(second, length / 2)
        });
    }
    check(
        "one address with a run of dots in it".to_owned(),
        &|length| format!("https://a.b/{}a", fill(".", length - 13)),
    );
    assert!(
        slow.is_empty(),
        "four times the text took more than {MOST} times as long to read:\n{}",
        slow.join("\n"),
    );
}
