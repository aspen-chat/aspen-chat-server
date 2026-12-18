//! Aspen fork: blocks that upstream builds an unbalanced tree from, and panics on (`../README.md`),
//! as micromark reads them, and how many containers are opened in one another.

use markdown::{mdast::Node, to_mdast_with_parts, ParseOptions};

/// The tree of `source`, each node as its name and its children's.
fn shape(source: &str) -> String {
    shape_within(source, usize::MAX)
}

/// [`shape`], with no more than `max_containers` opened in one another.
fn shape_within(source: &str, max_containers: usize) -> String {
    fn write(node: &Node, into: &mut String) {
        into.push_str(match node {
            Node::Root(_) => "root",
            Node::List(_) => "list",
            Node::ListItem(_) => "item",
            Node::Blockquote(_) => "quote",
            Node::FootnoteDefinition(_) => "footnote",
            Node::Code(_) => "code",
            Node::Heading(_) => "heading",
            Node::Paragraph(_) => "paragraph",
            Node::Link(_) => "link",
            Node::Table(_) => "table",
            Node::TableRow(_) => "row",
            Node::TableCell(_) => "cell",
            Node::Text(text) => &text.value,
            other => panic!("unexpected {:?}", other),
        });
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
