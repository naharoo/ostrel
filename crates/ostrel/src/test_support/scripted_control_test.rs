use super::*;

async fn call(url: &str, path: &str) -> (u16, String) {
    let answered = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        reqwest::Client::new().get(format!("{url}{path}")).send(),
    )
    .await
    .expect("the scripted port answers within the bound")
    .expect("the scripted port is reachable");
    let status = answered.status().as_u16();
    (status, answered.text().await.expect("a body"))
}

#[tokio::test]
async fn the_answers_come_in_order_and_what_was_asked_is_recorded() {
    let control = ScriptedControl::start(vec![
        Answer::json(200, "{\"a\":1}"),
        Answer::problem(404, "{\"b\":2}"),
    ])
    .await;

    let first = call(&control.url, "/one?x=1").await;
    let second = call(&control.url, "/two").await;
    let third = call(&control.url, "/three").await;

    assert_eq!(first, (200, "{\"a\":1}".to_owned()));
    assert_eq!(second, (404, "{\"b\":2}".to_owned()));
    assert_eq!(third, (599, "unscripted".to_owned()));
    let seen: Vec<_> = control
        .seen()
        .into_iter()
        .map(|seen| (seen.method, seen.path, seen.query))
        .collect();
    assert_eq!(
        seen,
        vec![
            ("GET".to_owned(), "/one".to_owned(), Some("x=1".to_owned())),
            ("GET".to_owned(), "/two".to_owned(), None),
            ("GET".to_owned(), "/three".to_owned(), None),
        ]
    );
}

#[tokio::test]
async fn a_port_started_by_path_answers_each_path_with_its_answer_in_any_order_and_any_number_of_times()
 {
    let control = ScriptedControl::start_by_path(|url| {
        vec![
            ("/a", Answer::json(200, &format!("{{\"a\":\"{url}\"}}"))),
            ("/b", Answer::problem(404, "{\"b\":2}")),
        ]
    })
    .await;

    let b = call(&control.url, "/b").await;
    let a = call(&control.url, "/a").await;
    let a_again = call(&control.url, "/a").await;
    let other = call(&control.url, "/c").await;

    assert_eq!(b, (404, "{\"b\":2}".to_owned()));
    assert_eq!(a, (200, format!("{{\"a\":\"{}\"}}", control.url)));
    assert_eq!(a_again, a);
    assert_eq!(other, (599, "unscripted".to_owned()));
    assert_eq!(control.seen().len(), 4);
}

#[tokio::test]
async fn an_answer_can_name_the_url_of_the_port_that_gives_it() {
    let control = ScriptedControl::start_with(|url| {
        vec![Answer::json(200, &format!("{{\"self\":\"{url}\"}}"))]
    })
    .await;

    let (status, body) = call(&control.url, "/").await;

    assert_eq!(status, 200);
    assert_eq!(body, format!("{{\"self\":\"{}\"}}", control.url));
}
