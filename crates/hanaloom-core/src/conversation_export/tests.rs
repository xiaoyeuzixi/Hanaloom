use super::*;

#[test]
fn shared_code_keeps_json_and_markup_without_consuming_the_next_section() {
    let privacy = Privacy {
        prompts: vec![],
        service_hosts: Default::default(),
    };
    let body = privacy.body("示例\n~~~json\n[\"<tag>&\", \"token: sample-value\"]");
    assert!(body.contains("[\"<tag>&\"") && !body.contains("sample-value"));
    assert!(body.ends_with("\n~~~"));
}

#[test]
fn document_pages_preserve_unicode_and_reject_mixed_snapshots() {
    let body = format!("A{}", "交付✅".repeat(40_000));
    let mut joined = String::new();
    let mut cursor = None;
    loop {
        let page = document_page(&body, cursor.as_ref()).unwrap();
        joined.push_str(page["markdown"].as_str().unwrap());
        cursor = serde_json::from_value(page["nextCursor"].clone()).unwrap();
        if cursor.is_none() {
            break;
        }
        assert_eq!(
            document_page("已更新", cursor.as_ref()).unwrap_err().code,
            "export_cursor"
        );
    }
    assert_eq!(joined, body);
}
