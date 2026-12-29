//! Optional helper (not part of the test suite unless `LH_SEED_HOME` is set): creates
//! sessions with very long titles — one still in the probe (no plan yet), one with a
//! plan — to check wrapping and the subtitle of the "recent topics" cards.
//!
//! ```sh
//! LH_SEED_HOME=/tmp/demo cargo test --test seed_long -- --nocapture
//! ```

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seed_long_titles() {
    let Ok(home) = std::env::var("LH_SEED_HOME") else { return };
    std::env::set_var("HOME", &home);
    std::fs::create_dir_all(format!("{home}/.learningharness/sessions")).unwrap();

    let long_title = "Очень длинное название темы про линейную алгебру и её применение в машинном обучении и компьютерном зрении";
    use learningharness::store::Event;

    // Still probing: no plan nodes, so the subtitle must not repeat the phase label.
    let mut store = learningharness::store::Store::create(long_title).unwrap();
    store.append(&Event::Header { title: long_title.into(), created: chrono::Utc::now() }).unwrap();
    store.append(&Event::Phase { phase: learningharness::agent::Phase::Probe }).unwrap();
    store.append(&Event::User { text: long_title.into(), synthetic: false, attachments: vec![] }).unwrap();

    // With a plan: the subtitle shows node progress.
    let title2 = "Короткая тема с планом и очень длинным подзаголовком про проекции векторов на подпространства";
    let mut store2 = learningharness::store::Store::create(title2).unwrap();
    store2.append(&Event::Header { title: title2.into(), created: chrono::Utc::now() }).unwrap();
    store2.append(&Event::Phase { phase: learningharness::agent::Phase::Teach }).unwrap();
    store2.append(&Event::Assistant {
        text: String::new(),
        tool_calls: vec![learningharness::agent::tools::ToolCall {
            id: "p".into(),
            name: "update_plan".into(),
            arguments: serde_json::json!({
                "nodes": [
                    {"id": "a", "title": "Первый шаг с очень длинным названием узла", "summary": ""},
                    {"id": "b", "title": "Второй", "summary": ""},
                    {"id": "c", "title": "Третий", "summary": ""}
                ],
                "edges": []
            }),
        }],
    }).unwrap();
    store2.append(&Event::Tool { call_id: "p".into(), name: "update_plan".into(), result: serde_json::json!({"ok": true}) }).unwrap();
    store2.append(&Event::Assistant {
        text: String::new(),
        tool_calls: vec![learningharness::agent::tools::ToolCall {
            id: "done-a".into(),
            name: "complete_node".into(),
            arguments: serde_json::json!({"node_id": "a"}),
        }],
    }).unwrap();
    store2.append(&Event::Tool { call_id: "done-a".into(), name: "complete_node".into(), result: serde_json::json!({"ok": true}) }).unwrap();
    eprintln!("seeded into {home}");
}
