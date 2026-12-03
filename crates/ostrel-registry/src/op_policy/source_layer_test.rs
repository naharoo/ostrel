use super::*;

#[test]
fn source_layers_display_as_their_spec_names() {
    let names: Vec<String> = [
        SourceLayer::Builtin,
        SourceLayer::Cluster,
        SourceLayer::Service,
        SourceLayer::Op,
        SourceLayer::GroupOverride,
        SourceLayer::Caller,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();

    assert_eq!(
        names,
        [
            "builtin",
            "cluster",
            "service",
            "op",
            "group_override",
            "caller"
        ]
    );
}

#[test]
fn sourced_value_keeps_its_value_and_source_layer() {
    let sourced = Sourced::new(7_u32, SourceLayer::Service);

    assert_eq!(sourced.value, 7);
    assert_eq!(sourced.source, SourceLayer::Service);
}
