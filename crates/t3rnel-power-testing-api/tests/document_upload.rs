//! Uploading a document, against a real Postgres (skipped when no test database URL is set).

use axum::{extract::{Path, State}, Json};
use std::sync::Arc;
use t3rnel_power_testing_api::{governance::{ingest_document, IngestDoc}, ApiState};
use t3rnel_power_testing_bus::Bus;
use t3rnel_power_testing_core::RunId;
use t3rnel_power_testing_host::tier0::DbInbox;
use t3rnel_power_testing_store::{self as store, ProjectConfig, Store};

#[tokio::test]
async fn an_upload_stores_the_document_and_leaves_its_claims_to_the_archivist() {
    let Ok(url) = std::env::var("T3PT_TEST_DATABASE_URL").or_else(|_| std::env::var("DATABASE_URL"))
    else {
        return;
    };
    let st = Store::connect(&url).await.unwrap();
    let proj = store::projects::create(&st, "upload-test", "live", &ProjectConfig::default()).await.unwrap();
    let state = ApiState::new(st.clone(), Bus::new(st.clone()), Arc::new(DbInbox { store: st.clone() }), None);
    let upload = async |doc_type: &str, extract: bool| {
        let doc: IngestDoc = serde_json::from_value(serde_json::json!({
            "title": doc_type,
            "doc_type": doc_type,
            "body": format!("# {doc_type} {extract}\n\nThe owner decided this in May. An expired code is refused with status 401.\n"),
            "extract_claims": extract,
        }))
        .unwrap();
        ingest_document(State(state.clone()), Path(proj.id.to_string()), Json(doc)).await.unwrap().0
    };

    let spec = upload("spec", true).await;
    assert_eq!(spec["span_count"], 3);
    assert_eq!(spec["claims_extracted"], 0);
    assert_eq!(spec["extraction"], "pending");
    assert!(store::claims::for_project(&st, proj.id, None).await.unwrap().is_empty(), "sentences are not claims");
    for (doc_type, extract) in [("issues", true), ("runbook", true), ("guide", false)] {
        assert_eq!(upload(doc_type, extract).await["extraction"], "none", "{doc_type}");
    }

    let parts = store::misc::unread_document_parts(&st, proj.id, RunId::new()).await.unwrap();
    assert_eq!(parts.len(), 1, "only the specification goes to the Archivist");
    assert_eq!(parts[0].document_id.to_string(), spec["id"].as_str().unwrap());
}
