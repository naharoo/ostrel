//! The product's stylesheet starts from the reference's design tokens, unchanged in name and value, in both themes:
//! the reference's contrast check (`docs/design/ui/_generator/contrast.py`, which finds every text and UI colour
//! pair of its tokens meeting WCAG AA in both themes) therefore holds for the product.

const REFERENCE: &str = include_str!("../../../../docs/design/ui/styles.css");
const PRODUCT: &str = include_str!("static/ostrel.css");

fn squeezed(css: &str) -> String {
    css.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The `--name: value;` declarations of `css`, each squeezed to one line.
fn tokens(css: &str) -> Vec<String> {
    let text = squeezed(css);
    let mut found = Vec::new();
    let mut rest = text.as_str();
    while let Some(start) = rest
        .find(" --")
        .or_else(|| rest.strip_prefix("--").map(|_| 0))
    {
        let tail = &rest[start..];
        let Some(end) = tail.find(';') else { break };
        let declaration = tail[..=end].trim();
        if declaration.starts_with("--") && declaration.contains(':') {
            found.push(declaration.to_owned());
        }
        rest = &tail[end + 1..];
    }
    found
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
