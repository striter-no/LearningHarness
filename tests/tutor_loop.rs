//! End-to-end tutor loop against the scripted mock server: probe (binary search) → plan →
//! teach → done → exam → report, plus resuming a session from disk.

use learningharness::agent::{Engine, Next};
use learningharness::config::{Config, ModelDef, ModelRef, Provider};
use learningharness::llm::LlmClient;
use learningharness::agent::Phase;
use learningharness::store::{self, Answer, Item, NodeStatus};

fn config_with(base_url: &str) -> Config {
    let mut cfg = Config::default();
    cfg.providers.push(Provider {
        name: "Mock".into(),
        base_url: base_url.to_string(),
        api_key: String::new(),
        proxy: String::new(),
        models: vec![ModelDef { id: "mock".into(), label: String::new() }],
    });
    cfg.models.default = Some(ModelRef { provider: "Mock".into(), model: "mock".into() });
    cfg
}

fn client(cfg: &Config) -> LlmClient {
    let (p, m) = cfg.model_for(learningharness::config::Role::Tutor).unwrap();
    LlmClient::new(p, &m.id).unwrap()
}

/// Tests change `$HOME` (process-global), so they must not run concurrently.
static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn temp_home() -> learningharness::config::Config {
    Config::default()
}

/// Drive the engine with the mock until it needs input, answering pending questions.
async fn drive(engine: &mut Engine, client: &LlmClient, answer: impl Fn() -> Answer) -> Next {
    let mut text = String::new();
    let mut next = learningharness::agent::runner::run(engine, client, |d| text.push_str(&d)).await.expect("run");
    let mut guard = 0;
    while next == Next::WaitForAnswer {
        engine.answer_pending(answer()).expect("answer");
        next = learningharness::agent::runner::run(engine, client, |d| text.push_str(&d)).await.expect("run after answer");
        guard += 1;
        assert!(guard < 100, "too many questions");
    }
    let _ = &mut text;
    next
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_loop_probe_plan_teach_exam() {
    let _guard = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let server = learningharness::mock::MockServer::start().await.unwrap();
    let cfg = config_with(&server.base_url());
    let home = temp_home();
    let _ = home;
    // Point the session store at a temporary home for this process.
    std::env::set_var("HOME", std::env::temp_dir().join(format!("lh-home-{}", std::process::id())).to_str().unwrap());
    std::fs::create_dir_all(std::env::var("HOME").unwrap()).unwrap();

    let mut engine = Engine::create("Линейная алгебра: проекции и собственные векторы", &cfg).unwrap();
    assert_eq!(engine.state.phase, Phase::Probe);
    let client = client(&cfg);
    let always_right = || Answer { answer: "A. Скалярное произведение".into(), reasoning: "Проекция — это тень".into(), confidence: Some(80), correct: Some(true), dont_know: false, attachments: vec![], skipped: false };

    // The mock drives the whole lesson: probe (binary search with verdicts) → plan → teach.
    let next = drive(&mut engine, &client, always_right).await;
    assert_eq!(next, Next::Idle, "the lesson runs to a plain-text turn");
    assert_eq!(engine.state.phase, Phase::Done, "all nodes completed");
    assert_eq!(engine.state.plan.nodes.len(), 3);
    assert!(engine.state.plan.all_done());
    assert_eq!(engine.state.probe.ladders.len(), 2);
    assert!(engine.state.probe.ladders[0].levels.len() == 5);
    // Binary search: 5 levels → at most 3 questions per strand.
    assert!(engine.state.probe.attempts.len() <= 6, "{:?}", engine.state.probe.attempts);
    assert!(engine.state.probe.attempts.iter().all(|a| a.2), "always-right answers pass every level");
    assert_eq!(engine.state.probe.progress[0].lo, 4, "the whole ladder was passed");

    // Files were written for Obsidian.
    let dir = engine.dir.clone();
    let plan = std::fs::read_to_string(dir.join("plan.md")).unwrap();
    assert!(plan.contains("- [x]"));
    assert!(plan.contains("```mermaid"));
    assert!(std::fs::read_to_string(dir.join("status.md")).unwrap().contains("завершено"));

    // Resume from disk: state is rebuilt from the transcript.
    let reopened = Engine::open(&dir, &cfg).unwrap();
    assert_eq!(reopened.state.phase, Phase::Done);
    assert_eq!(reopened.state.plan.done_count(), 3);
    assert!(reopened.state.items.iter().any(|i| matches!(i, Item::AssistantText(t) if t.contains("тень"))));

    // Exam: 8 questions, then a report.
    let mut engine = reopened;
    engine.start_exam().unwrap();
    assert_eq!(engine.state.phase, Phase::Exam);
    let mut answered = 0;
    loop {
        let next = drive(&mut engine, &client, || Answer { answer: "$(a\\cdot u)u$".into(), reasoning: String::new(), confidence: None, correct: None, dont_know: false, attachments: vec![], skipped: false }).await;
        answered += 1;
        if engine.state.phase != Phase::Exam || next == Next::Idle && engine.state.exam.finished() {
            break;
        }
        assert!(answered < 30);
    }
    assert!(engine.state.exam.finished(), "exam report recorded");
    let report = engine.state.exam.report.as_ref().unwrap();
    assert_eq!(report.per_question.len(), 8);
    assert!(std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().starts_with("exam-")));

    // Free chat afterwards.
    engine.send_user_text("Что дальше?").unwrap();
    let next = drive(&mut engine, &client, always_right).await;
    assert_eq!(next, Next::Idle);
    let _ = NodeStatus::Done;
    let _ = store::validate_ladders;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mock_stream_raw_and_client() {
    let server = learningharness::mock::MockServer::start().await.unwrap();
    let cfg = config_with(&server.base_url());
    let client = client(&cfg);
    let (messages, tools) = (vec![learningharness::store::ApiMessage::user("hi")], vec![serde_json::json!({"name":"ask_question","parameters":{"type":"object"}})]);
    let response = client.chat_stream(&messages, &tools, |_d| {}).await.expect("stream");
    eprintln!("RESPONSE text={:?} calls={:?}", response.text, response.tool_calls);
    assert!(!response.tool_calls.is_empty() || !response.text.is_empty());
}

