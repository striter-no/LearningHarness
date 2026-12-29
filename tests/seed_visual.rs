//! Optional helper (not part of the test suite unless `LH_SEED_HOME` is set): creates
//! sessions for visual inspection of the chat layout — answered questions with
//! explanations, a pending question (answer form), long options and reasoning.
//!
//! ```sh
//! LH_SEED_HOME=/tmp/demo cargo test --test seed_visual -- --nocapture
//! ```

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seed_visual_sessions() {
    let Ok(home) = std::env::var("LH_SEED_HOME") else { return };
    std::env::set_var("HOME", &home);
    std::fs::create_dir_all(format!("{home}/.learningharness/sessions")).unwrap();

    use learningharness::agent::tools::ToolCall;
    use learningharness::store::Event;

    // 1. A teaching session with an answered check (explanation, reasoning) and a pending one.
    let mut store = learningharness::store::Store::create("Проекции и ортогональность").unwrap();
    store.append(&Event::Header { title: "Проекции и ортогональность".into(), created: chrono::Utc::now() }).unwrap();
    store.append(&Event::Phase { phase: learningharness::agent::Phase::Teach }).unwrap();
    store.append(&Event::User { text: "Объясни проекции".into(), synthetic: false, attachments: vec![] }).unwrap();
    store.append(&Event::Assistant {
        text: "Проекция — это **тень** вектора $a$ на направление $u$.\n\nЕсли $u$ единичный, то длина тени равна $a\\cdot u$, а сама проекция:\n\n$$\\operatorname{proj}_u a = (a\\cdot u)\\,u$$\n\n```rust\nfn project(a: &Vec3, u: &Vec3) -> Vec3 {\n    let d = a.dot(u) / u.dot(u); // скалярная проекция\n    u.scale(d)\n}\n```".into(),
        tool_calls: vec![],
    }).unwrap();
    // Answered check with an explanation.
    store.append(&Event::Assistant {
        text: String::new(),
        tool_calls: vec![ToolCall {
            id: "q1".into(),
            name: "ask_question".into(),
            arguments: serde_json::json!({
                "question": "Пусть $u$ единичный, а $a\\cdot u = 3$. Чему равна проекция $a$ на $u$?",
                "kind": "choice",
                "options": ["$3u$", "$3$", "$u/3$", "длину $a$ умножить на длину $u$ и взять очень длинный вариант ответа, который обязан переноситься, а не выезжать"],
                "correct_answer": [0],
                "purpose": "check",
                "node_id": "proj",
                "ask_confidence": true,
                "explanation": "Проекция равна $(a\\cdot u)u = 3u$: тень направлена вдоль $u$ и растянута на скалярное произведение.\n\nПроверьте себя: если бы $a\\cdot u$ был отрицательным, тень смотрела бы против $u$."
            }),
        }],
    }).unwrap();
    store.append(&Event::Tool { call_id: "q1".into(), name: "ask_question".into(), result: serde_json::json!({
        "kind": "choice", "answer": "A", "reasoning": "Тень вектора на направление пропорциональна u с коэффициентом скалярного произведения, поэтому 3u. Если бы произведение было отрицательным, тень смотрела бы в противоположную сторону, а это важная деталь, которую я держу в уме.",
        "confidence": 80, "correct": true, "dont_know": false
    }) }).unwrap();
    // A pending check (answer form + hidden composer).
    store.append(&Event::Assistant {
        text: "Теперь проверим понимание ортогональности.".into(),
        tool_calls: vec![ToolCall {
            id: "q2".into(),
            name: "ask_question".into(),
            arguments: serde_json::json!({
                "question": "Что можно сказать о тени вектора $a$ на направление ортогонального ему вектора $b$?",
                "kind": "free_text",
                "correct_answer": "Тень пуста — проекция равна нулевому вектору",
                "purpose": "check",
                "node_id": "orth",
                "ask_confidence": true
            }),
        }],
    }).unwrap();

    // 2. A short one for the rail letters.
    let mut store2 = learningharness::store::Store::create("Собственные значения").unwrap();
    store2.append(&Event::Header { title: "Собственные значения".into(), created: chrono::Utc::now() }).unwrap();
    store2.append(&Event::Phase { phase: learningharness::agent::Phase::Teach }).unwrap();

    // 3. An exploration chat (broad area, direction not chosen yet) + an attached PDF.
    let mut store4 = learningharness::store::Store::create("Линейная алгебра: с чего начать").unwrap();
    store4.append(&Event::Header { title: "Линейная алгебра: с чего начать".into(), created: chrono::Utc::now() }).unwrap();
    store4.append(&Event::Phase { phase: learningharness::agent::Phase::Explore }).unwrap();
    store4.append(&Event::User { text: "Хочу разобраться в линейной алгебре для машинного обучения, но тема огромная.".into(), synthetic: false, attachments: vec![] }).unwrap();
    store4.append(&Event::Source { name: "syllabus.pdf".into(), chars: 48_213 }).unwrap();
    store4.append(&Event::Assistant {
        text: "Внутри линейной алгебры для машинного обучения есть три больших направления:\n\n1. **Векторы и геометрия** — проекции, ортогональность, базисы.\n2. **Матрицы и преобразования** — что делает матрица, собственные значения.\n3. **Разложения** — SVD и его роль в сжатии и регрессии.\n\nС чего начать зависит от цели: для классического ML хватает 1–2, для глубокого обучения нужно всё. Предлагаю начать с «Проекций и ортогональности» — это фундамент. Нажмите «Начать изучение», когда определитесь.".into(),
        tool_calls: vec![],
    }).unwrap();
    let mut store3 = learningharness::store::Store::create("Ряды Фурье").unwrap();
    store3.append(&Event::Header { title: "Ряды Фурье".into(), created: chrono::Utc::now() }).unwrap();
    store3.append(&Event::Phase { phase: learningharness::agent::Phase::Probe }).unwrap();

    eprintln!("seeded into {home}");
}
