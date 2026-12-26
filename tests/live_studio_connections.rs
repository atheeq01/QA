use ui_automation::workspace::report_knowledge::embedding;

#[test]
#[ignore = "uses the locally configured Gemini embedding service with a synthetic connectivity message"]
fn studio_embedding_connection() {
    let status = embedding::test_connection();
    assert!(status.ok, "{}", status.message);
    assert!(status.key_configured);
}
