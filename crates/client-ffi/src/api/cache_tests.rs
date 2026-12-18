use super::*;

#[test]
fn cache_open_reports_unavailable_without_creating_a_scope_entry() {
    let directory = std::env::temp_dir().join(format!(
        "harmion-sdk-cache-{}-{}",
        std::process::id(),
        NEXT_CACHE.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let reply = cache_open(
        directory.to_str().unwrap(),
        r#"{"cluster_id":"c","node_id":"n","client_id":"app"}"#,
        r#"{"type":"kind","kind":"capture"}"#,
    );
    let json: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(json["ok"], true);
    assert_eq!(json["state"], "unavailable");
    assert_eq!(json["items"].as_object().unwrap().len(), 0);
    let handle = json["cache"].as_u64().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&cache_close(0, handle)).unwrap()["closed"],
        true
    );

    let unknown = cache_open(
        "",
        r#"{"cluster_id":"c","node_id":"n","client_id":"app"}"#,
        r#"{"type":"kind","kind":"capture"}"#,
    );
    assert_eq!(
        serde_json::from_str::<Value>(&unknown).unwrap()["error"]["code"],
        "invalid_cache"
    );
    let _ = std::fs::remove_dir_all(directory);
}
