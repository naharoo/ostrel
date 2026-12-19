use super::*;

#[test]
fn a_line_is_written_at_the_depth_it_was_opened_at() {
    let mut source = Source::new("    ");
    source.line("class A {");
    source.indent();
    source.line("int b;");
    source.dedent();
    source.line("}");

    assert_eq!(source.finish(), "class A {\n    int b;\n}\n");
}

#[test]
fn a_blank_line_carries_no_whitespace_whatever_the_depth() {
    let mut source = Source::new("  ");
    source.indent();
    source.line("a");
    source.blank();
    source.line("b");

    assert_eq!(source.finish(), "  a\n\n  b\n");
}

#[test]
fn a_block_opens_with_its_head_and_closes_with_its_tail_around_its_body() {
    let mut source = Source::new("    ");
    source.block("def f():", "", |source| {
        source.line("pass");
    });
    source.block("if (x) {", "}", |source| {
        source.line("y();");
    });

    assert_eq!(source.finish(), "def f():\n    pass\nif (x) {\n    y();\n}\n");
}

#[test]
fn dedenting_past_the_margin_stays_at_the_margin() {
    let mut source = Source::new("  ");
    source.dedent();
    source.line("a");

    assert_eq!(source.finish(), "a\n");
}

#[test]
fn a_multi_line_text_is_written_line_by_line_at_the_depth() {
    let mut source = Source::new("  ");
    source.indent();
    source.lines("a\n\nb");

    assert_eq!(source.finish(), "  a\n\n  b\n");
}
