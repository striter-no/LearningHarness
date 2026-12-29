//! A scripted OpenAI-compatible chat server used by the tests and the sandbox demo, so the
//! whole tutor loop can be exercised without a real model. It also serves as a protocol
//! reference for what the app sends and expects.
//!
//! Run it standalone with `cargo run --example mock_server` (listens on 127.0.0.1:8080).

use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub struct MockServer {
    pub addr: std::net::SocketAddr,
    task: Arc<tokio::task::JoinHandle<()>>,
}

impl MockServer {
    pub async fn start() -> std::io::Result<Self> {
        Self::start_at("127.0.0.1:0").await
    }

    pub async fn start_at(addr: &str) -> std::io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                tokio::spawn(serve(stream));
            }
        });
        Ok(Self { addr, task: Arc::new(task) })
    }

    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let (header_end, content_length) = loop {
        let n = match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
            let length = head.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
            }).unwrap_or(0);
            break (pos + 4, length);
        }
    };
    while buf.len() < header_end + content_length {
        let n = match stream.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
    }
    let body: Value = match serde_json::from_slice(&buf[header_end..header_end + content_length]) {
        Ok(v) => v,
        Err(_) => return,
    };
    let stream_mode = body["stream"].as_bool().unwrap_or(false);
    // Optional artificial latency so UI states (streaming, the activity line) can be
    // observed in manual and sandbox testing: LH_MOCK_DELAY_MS=4000 ./mock_server.
    if let Ok(ms) = std::env::var("LH_MOCK_DELAY_MS") {
        if let Ok(ms) = ms.parse::<u64>() {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
    }
    let response = respond(&body);
    if stream_mode {
        let (text, calls) = response;
        let chunk = |delta: Value| format!("data: {}\n\n", json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": Value::Null }] }));
        let mut out = String::new();
        out.push_str(&chunk(json!({ "role": "assistant", "content": "" })));
        for piece in text.chars().collect::<Vec<_>>().chunks(12) {
            out.push_str(&chunk(json!({ "content": piece.iter().collect::<String>() })));
        }
        for (i, call) in calls.iter().enumerate() {
            out.push_str(&chunk(json!({ "tool_calls": [{ "index": i, "id": call["id"], "type": "function", "function": { "name": call["function"]["name"], "arguments": "" } }] })));
            out.push_str(&chunk(json!({ "tool_calls": [{ "index": i, "function": { "arguments": call["function"]["arguments"] } }] })));
        }
        out.push_str(&format!("data: {}\n\n", json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": if calls.is_empty() { "stop" } else { "tool_calls" } }] })));
        out.push_str("data: [DONE]\n\n");
        let bytes = out.into_bytes();
        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).as_bytes()).await;
        let _ = stream.write_all(&bytes).await;
    } else {
        let (text, calls) = response;
        let message = if calls.is_empty() {
            json!({ "role": "assistant", "content": text })
        } else {
            json!({ "role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) }, "tool_calls": calls })
        };
        let body = json!({ "id": "chatcmpl-mock", "object": "chat.completion", "model": "mock", "choices": [{ "index": 0, "message": message, "finish_reason": if calls.is_empty() { "stop" } else { "tool_calls" } }], "usage": { "prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2 } });
        let bytes = body.to_string().into_bytes();
        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).as_bytes()).await;
        let _ = stream.write_all(&bytes).await;
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({ "id": id, "type": "function", "function": { "name": name, "arguments": args.to_string() } })
}

fn last<'a>(messages: &'a [Value], role: &str) -> Option<&'a Value> {
    messages.iter().rev().find(|m| m["role"] == role)
}

fn tool_results(messages: &[Value]) -> Vec<Value> {
    messages.iter().filter(|m| m["role"] == "tool").filter_map(|m| serde_json::from_str(m["content"].as_str().unwrap_or("")).ok()).collect()
}

fn has_call(messages: &[Value], name: &str) -> bool {
    messages.iter().any(|m| m["tool_calls"].as_array().is_some_and(|c| c.iter().any(|c| c["function"]["name"] == name)))
}

/// Count how many tool calls with `name` the conversation contains.
fn count_calls(messages: &[Value], name: &str) -> usize {
    messages.iter().map(|m| m["tool_calls"].as_array().map(|c| c.iter().filter(|c| c["function"]["name"] == name).count()).unwrap_or(0)).sum()
}

/// The scripted tutor: `(text, tool_calls)`.
pub fn respond(body: &Value) -> (String, Vec<Value>) {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let last_role = messages.last().map(|m| m["role"].as_str().unwrap_or("")).unwrap_or("");
    let last_tool = if last_role == "tool" { messages.last().and_then(|m| serde_json::from_str::<Value>(m["content"].as_str().unwrap_or("")).ok()) } else { None };
    let last_user = last(&messages, "user").map(|m| m["content"].as_str().unwrap_or("").to_string()).unwrap_or_default();
    let system = messages.first().map(|m| m["content"].as_str().unwrap_or("")).unwrap_or("");
    let n = count_calls(&messages, "x");

    if system.contains("PHASE: PROBE") {
        if !has_call(&messages, "submit_ladders") {
            let text = "Сначала я быстро проверю, что вам уже знакомо. Ответьте на несколько коротких вопросов.".to_string();
            let ladders = json!([
                { "strand": "Векторы и операции над ними", "levels": ["Понимать, что такое вектор и его координаты", "Складывать векторы и умножать на число", "Вычислять длину вектора и расстояние между точками", "Вычислять скалярное произведение и угол между векторами", "Находить проекцию вектора на направление"] },
                { "strand": "Линейные преобразования", "levels": ["Понимать, что матрица задаёт преобразование", "Умножать матрицу на вектор", "Умножать матрицы и понимать композицию", "Находить обратную матрицу", "Находить собственные значения и векторы"] }
            ]);
            return (text, vec![call("call_ladders", "submit_ladders", json!({ "ladders": ladders }))]);
        }
        if let Some(result) = &last_tool {
            if result.get("kind").is_some() {
                let passed = result["correct"].as_bool().unwrap_or(false);
                return (String::new(), vec![call(&format!("verdict-{n}"), "probe_verdict", json!({ "passed": passed, "note": "judged from the reasoning" }))]);
            }
        }
        if last_user.starts_with("PROBE strand") {
            let level: usize = last_user.split("level ").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse().ok()).unwrap_or(0);
            let strand = last_user.split('"').nth(1).unwrap_or("strand").to_string();
            let question = format!("Уровень {level} ветви «{strand}». Что равно **проекции** вектора $a$ на направление единичного вектора $u$?");
            return (
                "Сейчас задам вопрос.".to_string(),
                vec![call(&format!("probe-{n}"), "ask_question", json!({
                    "question": question, "kind": "choice", "options": ["Скалярное произведение $a\\cdot u$", "Вектор $a$ без изменения", "Длина $a$ умноженная на длину $u$"],
                    "correct_answer": [0], "purpose": "probe", "ask_confidence": true, "strand": strand, "level": level
                }))],
            );
        }
        if last_user.starts_with("Continue") {
            return (String::new(), vec![call(&format!("probe-retry-{n}"), "ask_question", json!({ "question": "Что такое вектор?", "kind": "choice", "options": ["Направленный отрезок", "Любое число"], "correct_answer": [0], "purpose": "probe", "strand": "Векторы и операции над ними", "level": 0 }))]);
        }
        return ("Давайте продолжим проверку.".into(), vec![]);
    }

    if system.contains("PHASE: PLAN") {
        let plan = json!({
            "nodes": [
                { "id": "projection", "title": "Проекция вектора", "summary": "Проекция как тень вектора на направление." },
                { "id": "orthogonality", "title": "Ортогональность и базисы", "summary": "Ортогональные векторы и разложение по базису." },
                { "id": "eigen", "title": "Собственные векторы", "summary": "Что transformation делает с направлением." }
            ],
            "edges": [ { "from": "projection", "to": "orthogonality" }, { "from": "orthogonality", "to": "eigen" } ]
        });
        return ("План готов: три коротких узла от проекции к собственным векторам.".to_string(), vec![call("call_plan", "update_plan", plan)]);
    }

    if system.contains("PHASE: EXAM") {
        // Only consider the conversation since the exam started.
        let start = messages.iter().position(|m| m["role"] == "tool" && m["content"].as_str().is_some_and(|c| c.contains("\"count\""))).map(|i| i.saturating_sub(1)).unwrap_or(0);
        let exam = &messages[start..];
        if !has_call(exam, "start_exam") {
            return (String::new(), vec![call("call_exam_start", "start_exam", json!({ "count": 8 }))]);
        }
        if last_user.starts_with("All") {
            let results = tool_results(exam);
            let verdicts: Vec<Value> = results.iter().filter(|r| r.get("kind").is_some()).map(|r| json!({ "passed": r["correct"].as_bool().unwrap_or(false), "comment": "Проверено по рассуждению." })).collect();
            return (String::new(), vec![call("call_exam_report", "exam_report", json!({ "questions": verdicts, "summary": "Экзамен завершён: повторите ортогональность." }))]);
        }
        let asked = exam.iter().map(|m| m["tool_calls"].as_array().map(|c| c.iter().filter(|c| c["function"]["name"] == "ask_question").count()).unwrap_or(0)).sum::<usize>();
        if asked < 8 {
            return (
                String::new(),
                vec![call(&format!("exam-{asked}"), "ask_question", json!({ "question": format!("Экзамен, вопрос {}. Чему равна проекция $a$ на $u$?", asked + 1), "kind": "free_text", "correct_answer": "$(a\\cdot u)u$", "purpose": "exam", "node_id": "projection" }))],
            );
        }
        return (String::new(), vec![]);
    }

    if system.contains("PHASE: EXPLORE") {
        // A research-chat sketch for visual tests: map the field, offer candidates.
        return (
            "Внутри линейной алгебры для машинного обучения есть три больших направления:\n\n1. **Векторы и геометрия** — проекции, ортогональность, базисы.\n2. **Матрицы и преобразования** — что делает матрица, собственные значения.\n3. **Разложения** — SVD и его роль в сжатии и регрессии.\n\nС чего начать зависит от цели: для классического ML хватает 1–2, для глубокого обучения нужно всё.\n\nПредлагаю начать с «Проекций и ортогональности» — это фундамент, на который опирается всё остальное. Нажмите «Начать изучение», когда определитесь.".to_string(),
            vec![],
        );
    }

    if system.contains("PHASE: DONE") {
        if last_user.starts_with("The exam is graded") {
            return ("Экзамен проверен. Обратите внимание на ортогональность.".to_string(), vec![]);
        }
        return ("Все узлы пройдены. Могу ответить на вопросы или предложить практику.".to_string(), vec![]);
    }

    // PHASE: TEACH
    let completed: Vec<String> = tool_results(&messages).into_iter().filter(|r| r.get("node_id").is_some()).map(|r| r["node_id"].as_str().unwrap_or("").to_string()).collect();
    let order = ["projection", "orthogonality", "eigen"];
    let Some(index) = order.iter().position(|id| !completed.contains(&id.to_string())) else {
        return ("Урок завершён: все три узла пройдены.".to_string(), vec![]);
    };
    if last_tool.as_ref().is_some_and(|r| r.get("kind").is_some()) {
        // A check was answered: mark the node complete.
        return (String::new(), vec![call(&format!("complete-{n}"), "complete_node", json!({ "node_id": order[index] }))]);
    }
    let explanation = match index {
        0 => "Проекция — это **тень** вектора $a$ на направление $u$.\n\nЕсли $u$ единичный, то длина тени равна скалярному произведению $a\\cdot u$, а сама проекция:\n\n$$\\operatorname{proj}_u a = (a\\cdot u)\\,u$$\n\nИнтуиция: чем ближе направления, тем длиннее тень.",
        1 => "Два вектора **ортогональны**, когда их скалярное произведение равно нулю — тень одного на другой пуста.\n\nОртогональный базис удобен: координаты в нём находятся простыми проекциями:\n\n$$x_i = a \\cdot e_i$$",
        _ => "Вектор $v$ называется **собственным** для преобразования $A$, если направление сохраняется:\n\n$$Av = \\lambda v$$\n\nЧисло $\\lambda$ показывает, во сколько раз растянулся вектор.",
    };
    let check_kind = if index == 1 { "free_text" } else { "choice" };
    let mut question = json!({ "question": match index { 0 => "Пусть $u$ единичный, а $a\\cdot u = 3$. Чему равна проекция $a$ на $u$?", 1 => "Что можно сказать о тени вектора $a$ на направление ортогонального ему вектора $b$?", _ => "Если $Av = -2v$, чему равно собственное значение?" }, "kind": check_kind, "purpose": "check", "node_id": order[index], "ask_confidence": true });
    if check_kind == "choice" {
        question["options"] = json!(if index == 0 { ["$3u$", "$3$", "$u/3$"] } else { ["$-2$", "$2$", "$-\\tfrac12$"] });
        question["correct_answer"] = json!([0]);
    } else {
        question["correct_answer"] = json!("Тень пуста — проекция равна нулевому вектору, так как a·b = 0");
    }
    (explanation.to_string(), vec![call(&format!("check-{n}"), "ask_question", question)])
}
