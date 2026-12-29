use super::*;
#[test]
fn interrupted_parser_resets_before_another_document() {
    let mut p = Parser::new();
    p.set_language(&tree_sitter_java::LANGUAGE.into()).unwrap();
    let src = format!("class X {{ {} }}", "int a;".repeat(6000));
    let mut polls = 0;
    let result = interruptible(&mut p, &src, || {
        polls += 1;
        polls > 2
    });
    assert!(matches!(result, Err(Error::Cancelled)));
    let next = "class Next {}";
    let tree = parse(&mut p, next, &Cancellation::default()).unwrap();
    assert_eq!(tree.root_node().end_byte(), next.len());
    assert!(!tree.root_node().has_error());
}
#[test]
fn inert_punctuation_does_not_inflate_work() {
    let c = Cancellation::default();
    for template in [
        "// @\r\n",
        "/* @ */",
        r#"String s="@";"#,
        "String s=\"\"\"\n@\n\"\"\";",
    ] {
        let a = template.replace('@', "!");
        let b = template.replace('@', &"!".repeat(50000));
        assert_eq!(estimate(&a, 0, &c), estimate(&b, 0, &c));
    }
}
