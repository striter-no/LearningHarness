//! Optional helper (not part of the test suite unless `LH_SEED_HOME` is set): populates
//! `$LH_SEED_HOME/.learningharness/sessions` with demo sessions in different learning phases,
//! driven by the scripted mock server. Used to inspect the GUI in states that would otherwise
//! take a long interactive run to reach.
//!
//! ```sh
//! LH_SEED_HOME=/tmp/demo cargo test --test seed_demo -- --nocapture
//! ```

use learningharness::agent::{Engine, Next};
use learningharness::config::{Config, ModelDef, ModelRef, Provider};
use learningharness::llm::LlmClient;
use learningharness::store::Answer;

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

async fn run(engine: &mut Engine, client: &LlmClient) -> Next {
    learningharness::agent::runner::run(engine, client, |_| {}).await.expect("run")
}

fn right() -> Answer {
    Answer { answer: "A. Скалярное произведение".into(), reasoning: "Проекция — это тень вектора, её длина равна скалярному произведению на единичный вектор.".into(), confidence: Some(80), correct: Some(true), dont_know: false, attachments: vec![], skipped: false }
}

fn wrong() -> Answer {
    Answer { answer: "B. Вектор без изменения".into(), reasoning: "Наверное, вектор просто остаётся прежним.".into(), confidence: Some(60), correct: Some(false), dont_know: false, attachments: vec![], skipped: false }
}

fn text(answer: &str, reasoning: &str) -> Answer {
    Answer { answer: answer.into(), reasoning: reasoning.into(), confidence: Some(50), correct: None, dont_know: false, attachments: vec![], skipped: false }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seed_demo_sessions() {
    let Ok(home) = std::env::var("LH_SEED_HOME") else { return };
    std::env::set_var("HOME", &home);
    std::fs::create_dir_all(format!("{home}/.learningharness/sessions")).unwrap();
    let server = learningharness::mock::MockServer::start().await.unwrap();
    let cfg = config_with(&server.base_url());
    let client = client(&cfg);

    // 1. Teaching, a choice check pending, right after an explanation with display math.
    let mut e = Engine::create("Projection of a vector onto a direction", &cfg).unwrap();
    let mut next = run(&mut e, &client).await;
    while next == Next::WaitForAnswer && e.state.phase == learningharness::agent::Phase::Probe {
        e.answer_pending(if e.state.probe.attempts.len() % 3 == 2 { wrong() } else { right() }).unwrap();
        next = run(&mut e, &client).await;
    }
    assert_eq!(next, Next::WaitForAnswer, "a teaching check is pending");
    assert_eq!(e.state.phase, learningharness::agent::Phase::Teach);

    // 2. Teaching, a free-text check pending (second node).
    let mut e = Engine::create("Orthogonality and orthogonal bases", &cfg).unwrap();
    next = run(&mut e, &client).await;
    let mut guard = 0;
    while next == Next::WaitForAnswer && guard < 40 {
        let pending = e.state.pending.as_ref().unwrap();
        let is_choice = pending.call.arguments.get("kind").and_then(|v| v.as_str()) == Some("choice");
        let teach = e.state.phase == learningharness::agent::Phase::Teach;
        e.answer_pending(if !teach { right() } else if is_choice { right() } else { text("Тень пуста", "Ортогональные векторы имеют нулевое скалярное произведение.") }).unwrap();
        next = run(&mut e, &client).await;
        guard += 1;
        if teach && e.state.plan.done_count() == 1 && next == Next::WaitForAnswer {
            break;
        }
    }
    assert_eq!(next, Next::WaitForAnswer);

    // 3. Exam in progress: two questions answered, the third pending.
    let mut e = Engine::create("Eigenvalues and eigenvectors", &cfg).unwrap();
    next = run(&mut e, &client).await;
    while next == Next::WaitForAnswer {
        let pending = e.state.pending.as_ref().unwrap();
        let is_choice = pending.call.arguments.get("kind").and_then(|v| v.as_str()) == Some("choice");
        e.answer_pending(if is_choice { right() } else { text("(a·u)u", "Проекция равна скалярному произведению, умноженному на u.") }).unwrap();
        next = run(&mut e, &client).await;
    }
    assert_eq!(e.state.phase, learningharness::agent::Phase::Done);
    e.start_exam().unwrap();
    for answered in 0..3 {
        next = run(&mut e, &client).await;
        assert_eq!(next, Next::WaitForAnswer, "exam question {answered}");
        if answered == 2 {
            break;
        }
        e.answer_pending(if answered == 0 { right() } else { text("2", "Собственное значение — множитель при v.") }).unwrap();
    }

    // 4. Finished: exam graded.
    let mut e = Engine::create("Linear transformations as matrices", &cfg).unwrap();
    next = run(&mut e, &client).await;
    while next == Next::WaitForAnswer {
        let pending = e.state.pending.as_ref().unwrap();
        let is_choice = pending.call.arguments.get("kind").and_then(|v| v.as_str()) == Some("choice");
        e.answer_pending(if is_choice { right() } else { text("Тень пуста", "a·b = 0") }).unwrap();
        next = run(&mut e, &client).await;
    }
    e.start_exam().unwrap();
    next = run(&mut e, &client).await;
    while next == Next::WaitForAnswer {
        let pending = e.state.pending.as_ref().unwrap();
        let is_choice = pending.call.arguments.get("kind").and_then(|v| v.as_str()) == Some("choice");
        e.answer_pending(if is_choice { right() } else { text("(a·u)u", "Скалярное произведение на направление.") }).unwrap();
        next = run(&mut e, &client).await;
    }
    assert!(e.state.exam.report.is_some(), "exam report");
    eprintln!("seeded into {home}");
}
