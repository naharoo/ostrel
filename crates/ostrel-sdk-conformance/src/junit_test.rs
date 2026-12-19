use super::{Case, render};

#[test]
fn a_suite_counts_its_cases_and_its_failures() {
    let report = render(
        "rust",
        &[
            Case {
                name: "a".to_owned(),
                failure: None,
            },
            Case {
                name: "b".to_owned(),
                failure: Some("it broke".to_owned()),
            },
        ],
    );
    assert_eq!(
        report,
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<testsuite name=\"rust\" tests=\"2\" failures=\"1\">\n",
            "  <testcase classname=\"rust\" name=\"a\"/>\n",
            "  <testcase classname=\"rust\" name=\"b\">\n",
            "    <failure message=\"it broke\">it broke</failure>\n",
            "  </testcase>\n",
            "</testsuite>\n"
        )
    );
}

#[test]
fn what_xml_reserves_is_escaped_in_names_and_failures() {
    let report = render(
        "s<&>",
        &[Case {
            name: "a\"b".to_owned(),
            failure: Some("x < y & \"z\" > 'w'\nnext".to_owned()),
        }],
    );
    assert!(report.contains("name=\"s&lt;&amp;&gt;\""), "{report}");
    assert!(report.contains("name=\"a&quot;b\""), "{report}");
    assert!(
        report.contains(
            "<failure message=\"x &lt; y &amp; &quot;z&quot; &gt; &apos;w&apos; next\">x &lt; y &amp; &quot;z&quot; &gt; &apos;w&apos;\nnext</failure>"
        ),
        "{report}"
    );
}

#[test]
fn an_empty_run_is_an_empty_suite() {
    assert_eq!(
        render("rust", &[]),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuite name=\"rust\" tests=\"0\" failures=\"0\">\n</testsuite>\n"
    );
}
