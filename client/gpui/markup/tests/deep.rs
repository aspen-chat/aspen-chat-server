//! Bodies nested far past what is drawn, read on a thread with the stack a test thread has, so
//! nothing reading one recurses as deep as it nests.

use aspen_client_markup::{mask_spoilers, parse, spoilered_links};

/// The longest message a deployment takes by default (`message_chars` in `aspen_wire::limits`).
const LENGTH: usize = 10_000;

fn read(content: &str) {
    parse(content);
    mask_spoilers(content, "[spoiler]");
    spoilered_links(content);
}

#[test]
fn deep_bodies_are_read_without_recursing_as_deep() {
    let mut lists = String::new();
    for depth in 0.. {
        let line = format!("{}- a\n", "  ".repeat(depth));
        if lists.len() + line.len() > LENGTH {
            break;
        }
        lists.push_str(&line);
    }
    let bodies = [
        "*a ".repeat(LENGTH / 3) + "||x||",
        "**a ".repeat(LENGTH / 4) + "||x||",
        "[".repeat(LENGTH) + "||x||" + &"](u)".repeat(LENGTH / 4),
        "> ".repeat(LENGTH / 2) + "||x||",
        ">".repeat(LENGTH) + "||x||",
        "- ".repeat(LENGTH / 2) + "||x||",
        "1. ".repeat(LENGTH / 3),
        lists,
        "~~a ".repeat(LENGTH / 4) + "||x||",
        "||".repeat(LENGTH),
        ">!".repeat(LENGTH / 2) + &"!<".repeat(LENGTH / 2),
        "`".repeat(LENGTH),
        "<".repeat(LENGTH),
        "\\".repeat(LENGTH),
        "&#".repeat(LENGTH / 2),
        "[^a]: ".repeat(LENGTH / 6),
        "| a ".repeat(LENGTH / 4) + "|\n" + &"|-".repeat(LENGTH / 4) + "|",
    ];
    for body in bodies {
        read(&body);
    }
}
