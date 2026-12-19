//! Aspen fork: blocks that upstream panics on, or lays out otherwise than micromark (`../README.md`),
//! as micromark reads them, and how many containers are opened in one another.

use markdown::{mdast::Node, to_mdast_with_parts, ParseOptions};

/// The tree of `source`, each node as its name and its children's, with what code and HTML hold in
/// brackets and `~` after a list or an item that is spread.
fn shape(source: &str) -> String {
    shape_within(source, usize::MAX)
}

/// [`shape`], with no more than `max_containers` opened in one another.
fn shape_within(source: &str, max_containers: usize) -> String {
    fn write(node: &Node, into: &mut String) {
        let held = match node {
            Node::Code(code) => Some(&code.value),
            Node::InlineCode(code) => Some(&code.value),
            Node::Html(html) => Some(&html.value),
            _ => None,
        };
        into.push_str(match node {
            Node::Root(_) => "root",
            Node::List(list) if list.spread => "list~",
            Node::List(_) => "list",
            Node::ListItem(item) if item.spread => "item~",
            Node::ListItem(_) => "item",
            Node::Blockquote(_) => "quote",
            Node::FootnoteDefinition(_) => "footnote",
            Node::Code(_) => "code",
            Node::Heading(_) => "heading",
            Node::Paragraph(_) => "paragraph",
            Node::ThematicBreak(_) => "break",
            Node::Definition(_) => "definition",
            Node::InlineCode(_) => "span",
            Node::Html(_) => "html",
            Node::Strong(_) => "strong",
            Node::Link(_) => "link",
            Node::Table(_) => "table",
            Node::TableRow(_) => "row",
            Node::TableCell(_) => "cell",
            Node::Text(text) => &text.value,
            other => panic!("unexpected {:?}", other),
        });
        if let Some(held) = held.filter(|held| !held.is_empty()) {
            into.push_str(&format!("[{held}]"));
        }
        if let Some(children) = node.children().filter(|children| !children.is_empty()) {
            into.push('(');
            for (index, child) in children.iter().enumerate() {
                if index > 0 {
                    into.push(' ');
                }
                write(child, into);
            }
            into.push(')');
        }
    }
    let mut written = String::new();
    let (tree, _) = to_mdast_with_parts(source, &ParseOptions::gfm(), max_containers)
        .expect("no MDX to refuse");
    write(&tree, &mut written);
    written
}

#[test]
fn an_item_after_one_that_ends_in_code_with_no_end() {
    assert_eq!(
        shape("- ```\n- b\n- c"),
        "root(list(item(code) item(paragraph(b)) item(paragraph(c))))"
    );
    assert_eq!(
        shape("- ```\n1. b"),
        "root(list(item(code)) list(item(paragraph(b))))"
    );
    assert_eq!(
        shape("- - ~~~\n  - b\n- c"),
        "root(list(item(list(item(code) item(paragraph(b)))) item(paragraph(c))))"
    );
}

#[test]
fn a_heading_whose_first_line_is_an_underline_under_nothing() {
    assert_eq!(shape("a\n=\n=\nb\n="), "root(heading(a) heading(=\nb))");
}

#[test]
fn white_space_before_a_line_ending_in_a_title() {
    assert_eq!(shape("[a](b 'c \nd')"), "root(paragraph(link(a)))");
}

#[test]
fn a_container_after_a_table_that_may_begin_html_where_the_document_ends() {
    // Only the end of the document says that `<` begins no HTML, and the line is read again.
    for (container, shape_of_it) in [
        ("- <", "list(item(paragraph(<)))"),
        ("> <!-", "quote(paragraph(<!-))"),
        ("[^a]: </", "footnote(paragraph(</))"),
    ] {
        assert_eq!(
            shape(&format!("a|b\n-|-\n{container}")),
            format!("root(table(row(cell(a) cell(b))) {shape_of_it})")
        );
        assert_eq!(
            shape(&format!("a|b\n-|-\nc\n{container}")),
            format!("root(table(row(cell(a) cell(b)) row(cell(c))) {shape_of_it})")
        );
    }
}

#[test]
fn what_starts_within_a_tab() {
    assert_eq!(shape(">\ta\n>\t \tb"), "root(quote(paragraph(a\nb)))");
    // A container takes the tab's first column, and what it holds starts after the tab.
    let tree = to_mdast_with_parts(">\t> a", &ParseOptions::gfm(), usize::MAX)
        .expect("no MDX to refuse")
        .0;
    let starts = |node: &Node| node.position().expect("a place").start.offset;
    let outer = &tree.children().expect("a quote")[0];
    let inner = &outer.children().expect("a quote in it")[0];
    let paragraph = &inner.children().expect("a paragraph")[0];
    assert_eq!([outer, inner, paragraph].map(starts), [0, 2, 4]);
}

#[test]
fn no_more_containers_are_opened_than_may_be() {
    // What would open one more is text.
    let source = "> - [^a]: > b";
    assert_eq!(
        shape_within(source, 4),
        "root(quote(list(item(footnote(quote(paragraph(b)))))))"
    );
    assert_eq!(
        shape_within(source, 3),
        "root(quote(list(item(footnote(paragraph(> b))))))"
    );
    // Those open from earlier lines count, and those that a line closes do not.
    assert_eq!(
        shape_within("> > a\n> > > b\n\n- - c", 2),
        "root(quote(quote(paragraph(a\n> b))) list(item(list(item(paragraph(c))))))"
    );
}

#[test]
fn a_tab_is_as_many_columns_as_it_fills() {
    // What the item holds starts at the tab's end, so a line at fewer columns is not in it.
    let after = "root(list(item(paragraph(a))) paragraph(b))";
    assert_eq!(shape("-\ta\n\n  b"), after);
    assert_eq!(shape("1.\ta\n\n   b"), after);
    assert_eq!(
        shape("-\ta\n\n\tb"),
        "root(list(item~(paragraph(a) paragraph(b))))"
    );
    // Code that starts within a tab keeps the columns that are not its block's.
    assert_eq!(shape(">\t\ta\n>\t\t\tb"), "root(quote(code[  a\n  \tb]))");
    assert_eq!(
        shape("- ```\n\ta\n\t\tb\n  ```"),
        "root(list(item(code[  a\n  \tb])))"
    );
}

#[test]
fn a_new_container_ends_the_text_before_it() {
    assert_eq!(
        shape("a\n1.     b\n       c"),
        "root(paragraph(a) list(item(code[b\nc])))"
    );
    assert_eq!(shape("a\n>     b"), "root(paragraph(a) quote(code[b]))");
    assert_eq!(
        shape("- a\n- -\n  b"),
        "root(list(item(paragraph(a)) item(list(item) paragraph(b))))"
    );
    // Text that ended a list is still open, so a list that does not start at one is not in it.
    assert_eq!(
        shape("- a\n\nb\n2. c"),
        "root(list(item(paragraph(a))) paragraph(b\n2. c))"
    );
}

#[test]
fn a_heading_s_text_is_all_between_its_ends() {
    assert_eq!(shape("# #a b"), "root(heading(#a b))");
    assert_eq!(shape("## c # d #"), "root(heading(c # d))");
    assert_eq!(shape("# # #"), "root(heading(#))");
    assert_eq!(shape("# #"), "root(heading)");
    assert_eq!(shape("# a#"), "root(heading(a#))");
}

#[test]
fn a_table_s_row_may_start_as_another_block_does() {
    assert_eq!(
        shape("**a** | b\n-|-\nitem | `c`"),
        "root(table(row(cell(strong(a)) cell(b)) row(cell(item) cell(span[c]))))"
    );
    assert_eq!(
        shape("item | b\n-|-"),
        "root(table(row(cell(item) cell(b))))"
    );
}

#[test]
fn an_underline_ends_its_heading() {
    assert_eq!(
        shape("a\n---\n---\nb"),
        "root(heading(a) break paragraph(b))"
    );
    assert_eq!(
        shape("> a\n> ---\nb"),
        "root(quote(heading(a)) paragraph(b))"
    );
    // A definition has no text to underline.
    assert_eq!(shape("[a]: b\n---"), "root(definition break)");
    assert_eq!(shape("[a]: b\n==="), "root(definition paragraph(===))");
}

#[test]
fn html_in_a_lazy_line() {
    assert_eq!(
        shape("- a\n</b>\nc\n\nd"),
        "root(list(item(paragraph(a) html[</b>])) paragraph(c) paragraph(d))"
    );
    assert_eq!(shape("> a\n<!-"), "root(quote(paragraph(a\n<!-)))");
}

#[test]
fn html_with_no_end_in_a_quote_that_ends_the_document() {
    assert_eq!(shape("> <!A\n"), "root(quote(html[<!A]))");
    assert_eq!(shape("- <!A\n"), "root(list(item(html[<!A\n])))");
}

#[test]
fn line_endings_at_the_ends_of_a_code_span() {
    assert_eq!(shape("`` a\nb\n``"), "root(paragraph(span[a\nb]))");
    assert_eq!(shape("`\r\na `"), "root(paragraph(span[a]))");
}

#[test]
fn an_empty_line_of_code_in_a_footnote_keeps_its_white_space() {
    assert_eq!(
        shape("[^a]: ```\n    b\n      \n    c"),
        "root(footnote(code[b\n      \nc]))"
    );
}

#[test]
fn empty_lines_after_a_list_are_not_in_it() {
    assert_eq!(
        shape("- a\n\n\nb"),
        "root(list(item(paragraph(a))) paragraph(b))"
    );
    assert_eq!(
        shape("- a\n- b\n\n\n- c"),
        "root(list~(item(paragraph(a)) item(paragraph(b)) item(paragraph(c))))"
    );
    let tree = to_mdast_with_parts("- a\n\n\nb", &ParseOptions::gfm(), usize::MAX)
        .expect("no MDX to refuse")
        .0;
    let list = &tree.children().expect("a list")[0];
    let item = &list.children().expect("an item")[0];
    let ends = |node: &Node| node.position().expect("a place").end.offset;
    assert_eq!([list, item].map(ends), [3, 3]);
}
