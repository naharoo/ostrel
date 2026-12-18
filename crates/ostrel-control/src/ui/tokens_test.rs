//! The product's stylesheet starts from the reference's design tokens, unchanged in name and value, in both themes:
//! the reference's contrast check (`docs/design/ui/_generator/contrast.py`, which finds every text and UI colour
//! pair of its tokens meeting WCAG AA in both themes) therefore holds for the product, as far as a declaration of
//! the product stylesheet is the one in force: this test finds each declaration, it does not follow the cascade, so
//! a later override would pass it. The proof that the pages as rendered meet contrast is axe's `color-contrast`
//! rule, which runs over every page in both themes (`m7_ui::a11y`); `contrast.py` is run by hand.

const REFERENCE: &str = include_str!("../../../../docs/design/ui/styles.css");
const PRODUCT: &str = include_str!("static/ostrel.css");

fn squeezed(css: &str) -> String {
    css.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The `--name: value;` declarations of `css`, each squeezed to one line.
fn tokens(css: &str) -> Vec<String> {
    squeezed(css)
        .split(';')
        .filter_map(|piece| {
            let declaration = piece.rsplit(['{', '}']).next().unwrap_or(piece).trim();
            (declaration.starts_with("--") && declaration.contains(':'))
                .then(|| format!("{declaration};"))
        })
        .collect()
}

#[test]
fn every_design_token_of_the_reference_is_in_the_product_stylesheet_with_the_same_value() {
    let product = squeezed(PRODUCT);
    let reference = tokens(REFERENCE);

    let missing: Vec<&String> = reference
        .iter()
        .filter(|declaration| !product.contains(declaration.as_str()))
        .collect();

    assert!(
        reference.len() > 100,
        "the reference holds {} tokens",
        reference.len()
    );
    assert_eq!(missing, Vec::<&String>::new());
}

#[test]
fn the_reference_tokens_are_found_where_both_themes_are_defined() {
    let reference = tokens(REFERENCE);

    assert!(
        reference
            .iter()
            .any(|declaration| declaration.contains("light-dark(")),
        "the themes are the two arms of light-dark()"
    );
}
