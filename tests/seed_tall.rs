//! Optional helper (not part of the test suite unless `LH_SEED_HOME` is set): creates a
//! session whose transcript exercises the layout features — tall LaTeX, code blocks,
//! a plan with formulas, user messages — for visual inspection of the GUI.
//!
//! ```sh
//! LH_SEED_HOME=/tmp/demo cargo test --test seed_tall -- --nocapture
//! ```

/// Seed a session with formulas, code and a LaTeX-bearing plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seed_tall_formulas() {
    let Ok(home) = std::env::var("LH_SEED_HOME") else { return };
    std::env::set_var("HOME", &home);
    std::fs::create_dir_all(format!("{home}/.learningharness/sessions")).unwrap();

    let mut store = learningharness::store::Store::create("Формулы и код").unwrap();
    use learningharness::store::Event;
    store.append(&Event::Header { title: "Формулы и код".into(), created: chrono::Utc::now() }).unwrap();
    store.append(&Event::Phase { phase: learningharness::agent::Phase::Teach }).unwrap();
    // A user message: rendered as the only bubble in the chat.
    store.append(&Event::User { text: "Покажи формулу проекции и пример кода".into(), synthetic: false, attachments: vec![] }).unwrap();
    store.append(&Event::Assistant {
        text: "Разберём выражения разной высоты. Дробь внутри дроби: $\\frac{\\frac{a}{b}}{c}$ вложена в текст, а рядом сумма $\\sum_{i=1}^{n} x_i^2$ и корень $\\sqrt{\\frac{x^2+1}{x-1}}$.\n\nОтображаемая формула с пределами:\n\n$$\\int_0^1 \\frac{x^2 + \\sqrt{x}}{x + 1} \\, dx = \\frac{\\pi}{4} - \\frac{1}{2}$$\n\nИ совсем высокая конструкция:\n\n$$\\left( \\sum_{k=1}^{n} \\frac{1}{k} \\right)^2 \\geq \\sum_{k=1}^{n} \\frac{1}{k^2}$$\n\nА вот пример на Rust — проекция вектора:\n\n```rust\nfn project(a: &Vec3, u: &Vec3) -> Vec3 {\n    let d = a.dot(u) / u.dot(u); // скалярная проекция\n    u.scale(d)\n}\n```\n\nИ на Python:\n\n```python\ndef project(a, u):\n    \"\"\"Проекция вектора a на направление u.\"\"\"\n    d = sum(x * y for x, y in zip(a, u)) / sum(y * y for y in u)\n    return [d * y for y in u]\n```\n\nТекст после кода, чтобы видеть отступы.".into(),
        tool_calls: vec![],
    }).unwrap();
    // A plan with LaTeX in node titles (rendered in the plan panel).
    store.append(&Event::Assistant {
        text: String::new(),
        tool_calls: vec![learningharness::agent::tools::ToolCall {
            id: "plan-1".into(),
            name: "update_plan".into(),
            arguments: serde_json::json!({
                "nodes": [
                    {"id": "proj", "title": "Проекция $\\mathrm{proj}_u a = (a\\cdot u)u$", "summary": "Тень вектора $a$ на направление $u$"},
                    {"id": "orth", "title": "Ортогональность $a \\cdot b = 0$", "summary": "Когда тень пуста"},
                    {"id": "eigen", "title": "Собственные значения $Av = \\lambda v$", "summary": "Направления, которые не поворачиваются"}
                ],
                "edges": [{"from": "proj", "to": "orth"}, {"from": "orth", "to": "eigen"}]
            }),
        }],
    }).unwrap();
    store.append(&Event::Tool { call_id: "plan-1".into(), name: "update_plan".into(), result: serde_json::json!({"ok": true}) }).unwrap();
    eprintln!("seeded into {home}");
}
