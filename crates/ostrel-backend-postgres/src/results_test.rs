use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_gateway_proto::identifiers::CallId;

use crate::backend::PostgresBackend;
use crate::schema::SchemaName;
use crate::settings::PostgresSettings;
use crate::test_server::TestServer;

async fn migrated(server: &TestServer) -> PostgresBackend {
    let backend = PostgresBackend::connect(
        PostgresSettings::new(
            &server.url,
            None,
            SchemaName::new("ostrel").unwrap(),
            NonZeroU32::new(2).unwrap(),
            Duration::from_secs(5),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    backend
        .migrate(ostrel_backend::LAYOUT_VERSION)
        .await
        .unwrap();
    backend
}

#[tokio::test]
async fn a_call_nobody_admitted_has_no_result_no_branch_results_and_no_status() {
    let server = TestServer::start("15-alpine").await.unwrap();
    let backend = migrated(&server).await;
    let unknown = CallId::generate();

    assert_eq!(backend.result(&unknown).await.unwrap(), None);
    assert_eq!(
        backend
            .branch_results(&unknown, &BTreeSet::new())
            .await
            .unwrap(),
        None
    );
    assert_eq!(backend.call_status(&unknown).await.unwrap(), None);
}
