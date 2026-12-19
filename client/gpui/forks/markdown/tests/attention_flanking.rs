//! Aspen fork: `*` and `_` written against each other open and close as CommonMark's flanking
//! rules say, as micromark-core-commonmark 2.0.4 reads them, while `~` keeps its exception
//! (`../README.md`). Each expected answer is what micromark with micromark-extension-gfm writes.

use markdown::{to_html_with_options, Options};

fn html(source: &str) -> String {
    to_html_with_options(source, &Options::gfm()).expect("no MDX to refuse")
}

#[test]
fn an_asterisk_after_a_letter_does_not_open_against_an_underscore() {
    assert_eq!(html("x*_a_*y"), "<p>x*<em>a</em>*y</p>");
}

#[test]
fn an_underscore_opening_against_an_asterisk_is_no_closer() {
    assert_eq!(
        html("*a _*b* c_*"),
        "<p><em>a <em><em>b</em> c</em></em></p>"
    );
}

#[test]
fn underscores_inside_words_do_not_flank_asterisks() {
    assert_eq!(html("*a_*b*_c*"), "<p><em>a_<em>b</em>_c</em></p>");
}

#[test]
fn markers_against_each_other_with_space_beyond_still_nest() {
    assert_eq!(html("*_a_*"), "<p><em><em>a</em></em></p>");
    assert_eq!(html("_*a*_"), "<p><em><em>a</em></em></p>");
    assert_eq!(html("***a***"), "<p><em><strong>a</strong></em></p>");
}

#[test]
fn strikethrough_markers_keep_their_exception() {
    assert_eq!(html("a*~~b~~*c"), "<p>a<em><del>b</del></em>c</p>");
    assert_eq!(html("*~~b~~*"), "<p><em><del>b</del></em></p>");
}

#[test]
fn a_marker_right_after_a_quote_s_mark_is_first_on_its_line() {
    assert_eq!(
        html("> **a b\n>**"),
        "<blockquote>\n<p>**a b\n**</p>\n</blockquote>"
    );
    assert_eq!(
        html("> a\n>**b**"),
        "<blockquote>\n<p>a\n<strong>b</strong></p>\n</blockquote>"
    );
}
