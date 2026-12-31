use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use axiom_agent_pool::auto_heal::{
    build_hole_prompt_with_obligations, clean_expression_output, solve_and_heal_with_engine,
};
use axiom_agent_pool::{
    patch_hole_in_source, solve_and_heal_with_config, AgentTaskPool, HoleStatus, PoolError,
    SolveConfig,
};
use serde_json::json;

const ABS_HOLE_SKELETON: &str = r#"
    fn safe_abs(x: Int) -> Int
        requires { x > -1000000, x < 1000000 }
        ensures { result >= 0 }
    {
        ?abs_impl
    }
"#;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvVarGuard {
    key: String,
    previous: Option<String>,
}

impl EnvVarGuard {
    fn set(key: &str, value: &str) -> Self {
        let previous = std::env::var(key).ok();
        std::env::set_var(key, value);
        Self {
            key: key.to_string(),
            previous,
        }
    }

    fn remove(key: &str) -> Self {
        let previous = std::env::var(key).ok();
        std::env::remove_var(key);
        Self {
            key: key.to_string(),
            previous,
        }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(prev) => std::env::set_var(&self.key, prev),
            None => std::env::remove_var(&self.key),
        }
    }
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct MockResponse {
    status: u16,
    reason: &'static str,
    body: Vec<u8>,
    chunked: bool,
}

impl MockResponse {
    fn json(status: u16, reason: &'static str, value: &serde_json::Value) -> Self {
        Self {
            status,
            reason,
            body: serde_json::to_vec(value).expect("serialize mock JSON"),
            chunked: false,
        }
    }

    fn json_chunked(value: &serde_json::Value) -> Self {
        Self {
            status: 200,
            reason: "OK",
            body: serde_json::to_vec(value).expect("serialize mock JSON"),
            chunked: true,
        }
    }

    fn raw(status: u16, reason: &'static str, body: &[u8]) -> Self {
        Self {
            status,
            reason,
            body: body.to_vec(),
            chunked: false,
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> CapturedRequest {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");

    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut temp).expect("read request bytes");
        assert!(n > 0, "client closed connection before completing headers");
        buf.extend_from_slice(&temp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
    }

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let req_line = lines.next().expect("request line");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().expect("valid content-length");
            }
            headers.insert(key, val);
        }
    }

    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut temp).expect("read request body");
        assert!(n > 0, "client closed connection before completing body");
        body.extend_from_slice(&temp[..n]);
    }
    body.truncate(content_length);

    CapturedRequest {
        method,
        path,
        headers,
        body: String::from_utf8(body).expect("UTF-8 request body"),
    }
}

fn write_http_response(stream: &mut std::net::TcpStream, resp: &MockResponse) {
    if resp.chunked {
        let header = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            resp.status, resp.reason
        );
        stream.write_all(header.as_bytes()).unwrap();
        for chunk in resp.body.chunks(17) {
            let size_line = format!("{:x}\r\n", chunk.len());
            stream.write_all(size_line.as_bytes()).unwrap();
            stream.write_all(chunk).unwrap();
            stream.write_all(b"\r\n").unwrap();
        }
        stream.write_all(b"0\r\n\r\n").unwrap();
    } else {
        let header = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            resp.status,
            resp.reason,
            resp.body.len()
        );
        stream.write_all(header.as_bytes()).unwrap();
        stream.write_all(&resp.body).unwrap();
    }
    stream.flush().unwrap();
}

fn spawn_mock_server(
    responses: Vec<MockResponse>,
) -> (String, thread::JoinHandle<Vec<CapturedRequest>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://{addr}");

    let handle = thread::spawn(move || {
        let mut captured = Vec::with_capacity(responses.len());
        for resp in responses {
            let (mut stream, _) = listener.accept().expect("accept connection");
            let req = read_http_request(&mut stream);
            captured.push(req);
            write_http_response(&mut stream, &resp);
        }
        captured
    });

    (base_url, handle)
}

fn openai_chat_reply(content: &str) -> serde_json::Value {
    json!({
        "choices": [
            {
                "message": {
                    "role": "assistant",
                    "content": content
                }
            }
        ]
    })
}

#[test]
fn type_repair_keeps_prior_models_distinct_from_the_current_diagnostic() {
    let replies =
        ["x", "true", "0"].map(|text| MockResponse::json(200, "OK", &openai_chat_reply(text)));
    let (url, requests) = spawn_mock_server(replies.into());
    let mut pool = AgentTaskPool::from_source(
        "fn f(x: Int) -> Int requires { x == 1 } ensures { result == 0 } { ?h }",
    )
    .unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        max_steps: 3,
        ..Default::default()
    };
    let out = axiom_agent_pool::llm::solve_and_heal_report(&mut pool, "h", &config, true).unwrap();
    let requests = requests.join().unwrap();
    let request: serde_json::Value = serde_json::from_str(&requests[2].body).unwrap();
    let prompt = request["messages"][1]["content"].as_str().unwrap();
    let (diagnostic, earlier) = prompt
        .split_once("Previously failed")
        .expect("retain earlier evidence");
    assert!(diagnostic.contains("Type error") && !diagnostic.contains("Counter-Example"));
    assert!(earlier.contains("f::ensures_0") && earlier.contains("x = 1 (Int)"));
    assert!(out.success && out.history[1].failed_obligations.is_empty());
}

#[test]
fn http_failures_preserve_known_usage_and_redact_the_error_report() {
    let reply = json!({
        "error": "failed while processing sk-private-credential-1234567890",
        "usage": {"prompt_tokens": 7, "completion_tokens": 2, "total_tokens": 9}
    });
    let (url, requests) = spawn_mock_server(vec![MockResponse::json(500, "Error", &reply)]);
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        ..Default::default()
    };
    let out =
        axiom_agent_pool::llm::solve_and_heal_report(&mut pool, "abs_impl", &config, true).unwrap();
    assert_eq!(requests.join().unwrap().len(), 1);
    assert_eq!((out.model_calls, out.strict_submissions), (1, 0));
    assert!(out.history.is_empty() && pool.commits().is_empty());
    assert_eq!(out.usage.total_tokens, Some(9));
    assert_eq!(out.usage.prompt_tokens, Some(7));
    assert_eq!(out.usage.completion_tokens, Some(2));
    let error = out.infrastructure_error.unwrap();
    assert!(error.contains("HTTP 500") && !error.contains("sk-private-credential"));
}

#[test]
fn contradictory_usage_does_not_report_an_understated_total() {
    let mut reply = openai_chat_reply("true");
    reply["usage"] = json!({"prompt_tokens": 7, "completion_tokens": 2, "total_tokens": 3});
    let (url, requests) = spawn_mock_server(vec![MockResponse::json(200, "OK", &reply)]);
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        max_steps: 1,
        ..Default::default()
    };
    let out =
        axiom_agent_pool::llm::solve_and_heal_report(&mut pool, "abs_impl", &config, true).unwrap();
    assert_eq!(requests.join().unwrap().len(), 1);
    assert_eq!(out.usage, Default::default());
}

#[test]
fn provider_interruptions_preserve_the_bill_without_submitting_a_partial_answer() {
    for reason in ["length", "cancelled", "content_filter"] {
        let mut reply = openai_chat_reply("0");
        reply["choices"][0]["finish_reason"] = json!(reason);
        reply["usage"] = json!({"total_tokens": 31});
        let (url, requests) = spawn_mock_server(vec![MockResponse::json(200, "OK", &reply)]);
        let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
        let config = SolveConfig {
            engine: "ollama".into(),
            base_url: Some(url),
            max_steps: 3,
            ..Default::default()
        };
        let out =
            axiom_agent_pool::llm::solve_and_heal_report(&mut pool, "abs_impl", &config, true)
                .unwrap();
        assert_eq!(requests.join().unwrap().len(), 1);
        assert_eq!((out.model_calls, out.strict_submissions), (1, 0));
        assert!(out.history.is_empty() && !out.success && pool.commits().is_empty());
        let report = serde_json::to_value(out).unwrap();
        assert_eq!(report["stop_reason"], "infrastructure_error");
        assert!(report["infrastructure_error"]
            .as_str()
            .unwrap()
            .contains("incomplete"));
        assert_eq!(report["total_tokens"], 31);
        assert!(report["prompt_tokens"].is_null());
    }
}

#[test]
fn undeclared_effect_feedback_uses_current_permissions_and_never_claims_a_model() {
    let (url, requests) = spawn_mock_server(
        ["Other.fetch(x)", "x"]
            .map(|text| MockResponse::json(200, "OK", &openai_chat_reply(text)))
            .into(),
    );
    let mut pool = AgentTaskPool::from_source(
        "effect Other { fn fetch(x: Int): Int }
         effect Allowed { fn write(x: Int): () }
         fn f(x: Int) -> Int with [Allowed] ensures { result == x } { ?body }",
    )
    .unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        max_steps: 2,
        ..Default::default()
    };
    let out =
        axiom_agent_pool::llm::solve_and_heal_report(&mut pool, "body", &config, true).unwrap();
    // Even the replacement is in an effectful function. No SMT proof is possible.
    assert!(!out.success);
    assert_eq!(out.model_calls, 2);
    assert!(out
        .infrastructure_error
        .as_deref()
        .unwrap()
        .contains("skipped"));
    let requests = requests.join().unwrap();
    let request: serde_json::Value = serde_json::from_str(&requests[1].body).unwrap();
    let prompt = request["messages"][1]["content"].as_str().unwrap();
    assert!(
        prompt.contains("undeclared effect") && prompt.contains("Allowed"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("Other") && !prompt.contains("Counter-Example"),
        "{prompt}"
    );
    assert!(out.history[0].counter_example.is_none());
}

#[test]
fn capped_credit_repairs_keep_the_cap_and_overflow_models_separate() {
    let fix = "if deposit > max_cap - balance { max_cap } else { balance + deposit }";
    let replies = [
        "if deposit > 0 && balance == max_cap && balance < 9223372036854775807 { balance + 1 } else { balance }",
        "if balance + deposit > max_cap { max_cap } else { balance + deposit }",
        fix,
    ].map(|text| MockResponse::json(200, "OK", &openai_chat_reply(text)));
    let (url, requests) = spawn_mock_server(replies.into());
    let mut pool = AgentTaskPool::from_source(include_str!(
        "../../../examples/benchmark_hole_eval/tasks/t03_safe_capped_credit.ax"
    ))
    .unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        max_steps: 3,
        ..Default::default()
    };
    let outcome = solve_and_heal_with_config(&mut pool, "t03_capped_credit_impl", &config).unwrap();
    let requests = requests.join().unwrap();
    assert_eq!(requests.len(), 3);
    let request: serde_json::Value = serde_json::from_str(&requests[2].body).unwrap();
    let prompt = request["messages"][1]["content"].as_str().unwrap();
    for (index, kind) in [(0, "EnsuresClause(1)"), (1, "Overflow")] {
        let report = outcome.history[index]
            .failed_obligations
            .iter()
            .find(|ob| format!("{:?}", ob.kind) == kind)
            .expect("strict verifier should refute this obligation");
        let axiom_agent_pool::ObligationOutcome::Failed { counter_example } = &report.outcome
        else {
            panic!("expected a model")
        };
        assert!(
            prompt.contains(&format!("[{}] {kind}", report.id)),
            "{prompt}"
        );
        assert!(prompt.contains(&counter_example.to_string()), "{prompt}");
    }
    assert!(!prompt.contains(fix));
    assert_eq!(outcome.model_calls, 3);
    assert_eq!(outcome.strict_submissions, 3);
    assert!(outcome.success && pool.assemble_verified_module().is_ok());
}

#[test]
fn repeated_response_stops_without_a_hidden_retry_and_counts_reported_usage() {
    let responses = ["true", "(true)"].map(|candidate| {
        let mut reply = openai_chat_reply(candidate);
        reply["usage"] = json!({"prompt_tokens": 11, "completion_tokens": 2, "total_tokens": 13});
        MockResponse::json(200, "OK", &reply)
    });
    let (url, requests) = spawn_mock_server(responses.into());
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        max_steps: 10,
        ..Default::default()
    };
    let outcome = solve_and_heal_with_config(&mut pool, "abs_impl", &config).unwrap();
    assert_eq!(requests.join().unwrap().len(), 2);
    assert_eq!(outcome.model_calls, 2);
    assert_eq!(outcome.strict_submissions, 1);
    assert_eq!(outcome.duplicate_candidates, 1);
    assert!(!outcome.success && outcome.final_solution.is_none());
    let json = serde_json::to_value(outcome).unwrap();
    assert_eq!(json["stop_reason"], "stalled");
    assert_eq!(json["prompt_tokens"], 22);
    assert_eq!(json["completion_tokens"], 4);
    assert_eq!(json["total_tokens"], 26);
}

#[test]
fn openai_compat_two_step_self_heal_with_fenced_response() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_OPENAI_KEY_1";
    let _key_guard = EnvVarGuard::set(key_env, "sk-test-openai-secret");

    let (base_url, server) = spawn_mock_server(vec![
        MockResponse::json(200, "OK", &openai_chat_reply("x")),
        MockResponse::json(
            200,
            "OK",
            &openai_chat_reply("```axiom\nmatch x < 0 { true => -x, false => x }\n```"),
        ),
    ]);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "openai-compat".to_string(),
        model: Some("test-coder-model".to_string()),
        base_url: Some(base_url),
        api_key_env: Some(key_env.to_string()),
        temperature: Some(0.0),
        timeout_secs: 15,
        max_steps: 3,
    };

    let outcome = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect("openai-compat self-heal should succeed");

    let requests = server.join().expect("server thread");
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-test-openai-secret")
    );

    let req0: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(req0["model"], "test-coder-model");
    assert_eq!(req0["messages"][0]["role"], "system");
    assert_eq!(req0["messages"][1]["role"], "user");

    assert!(
        requests[1]
            .body
            .contains("Counter-Example Violating Contract"),
        "step 1 request must include Z3 counterexample feedback, got: {}",
        requests[1].body
    );

    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert_eq!(
        outcome.final_solution.as_deref(),
        Some("match x < 0 { true => -x, false => x }")
    );
    assert_eq!(pool.hole_status("abs_impl"), Some(HoleStatus::Verified));
    assert!(pool.is_complete());
}

#[test]
fn openai_provider_respects_custom_base_url_and_full_path() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_OPENAI_KEY_2";
    let _key_guard = EnvVarGuard::set(key_env, "sk-openai-direct");

    let (base_url, server) = spawn_mock_server(vec![MockResponse::json(
        200,
        "OK",
        &openai_chat_reply("match x < 0 { true => -x, false => x }"),
    )]);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "openai".to_string(),
        model: Some("gpt-4o-mini".to_string()),
        base_url: Some(format!("{base_url}/custom/v1/chat/completions")),
        api_key_env: Some(key_env.to_string()),
        temperature: None,
        timeout_secs: 15,
        max_steps: 2,
    };

    let outcome = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect("openai self-heal should succeed");
    let requests = server.join().unwrap();

    assert_eq!(requests[0].path, "/custom/v1/chat/completions");
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-openai-direct")
    );
    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 1);
}

#[test]
fn anthropic_two_step_self_heal_and_headers() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_ANTHROPIC_KEY";
    let _key_guard = EnvVarGuard::set(key_env, "sk-ant-test-secret");

    let (base_url, server) = spawn_mock_server(vec![
        MockResponse::json(
            200,
            "OK",
            &json!({
                "content": [{ "type": "text", "text": "x" }]
            }),
        ),
        MockResponse::json(
            200,
            "OK",
            &json!({
                "content": [{ "type": "text", "text": "```rust\nmatch x < 0 { true => -x, false => x }\n```" }]
            }),
        ),
    ]);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "anthropic".to_string(),
        model: Some("claude-sonnet-4-20250514".to_string()),
        base_url: Some(base_url),
        api_key_env: Some(key_env.to_string()),
        temperature: Some(0.0),
        timeout_secs: 15,
        max_steps: 3,
    };

    let outcome = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect("anthropic self-heal should succeed");
    let requests = server.join().unwrap();

    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/v1/messages");
    assert_eq!(
        requests[0].headers.get("x-api-key").map(String::as_str),
        Some("sk-ant-test-secret")
    );
    assert_eq!(
        requests[0]
            .headers
            .get("anthropic-version")
            .map(String::as_str),
        Some("2023-06-01")
    );

    let req0: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(req0["max_tokens"], 1024);
    assert!(req0["system"].as_str().is_some());
    assert_eq!(req0["messages"][0]["role"], "user");
    assert!(requests[1]
        .body
        .contains("Counter-Example Violating Contract"));

    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert_eq!(pool.hole_status("abs_impl"), Some(HoleStatus::Verified));
}

#[test]
fn gemini_two_step_self_heal_sends_key_in_header_not_url() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_GEMINI_KEY";
    let _key_guard = EnvVarGuard::set(key_env, "AIza-test-secret-never-in-url");

    let (base_url, server) = spawn_mock_server(vec![
        MockResponse::json(
            200,
            "OK",
            &json!({
                "candidates": [{
                    "content": { "parts": [{ "text": "x" }] }
                }]
            }),
        ),
        MockResponse::json(
            200,
            "OK",
            &json!({
                "candidates": [{
                    "content": { "parts": [{ "text": "```\nmatch x < 0 { true => -x, false => x }\n```" }] }
                }]
            }),
        ),
    ]);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "gemini".to_string(),
        model: Some("gemini-2.5-flash".to_string()),
        base_url: Some(base_url),
        api_key_env: Some(key_env.to_string()),
        temperature: Some(0.1),
        timeout_secs: 15,
        max_steps: 3,
    };

    let outcome = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect("gemini self-heal should succeed");
    let requests = server.join().unwrap();

    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].path,
        "/v1beta/models/gemini-2.5-flash:generateContent"
    );
    assert!(
        !requests[0].path.contains("AIza-test-secret-never-in-url")
            && !requests[0].path.contains("key="),
        "Gemini API key MUST NEVER appear in URL query params: {}",
        requests[0].path
    );
    assert_eq!(
        requests[0]
            .headers
            .get("x-goog-api-key")
            .map(String::as_str),
        Some("AIza-test-secret-never-in-url")
    );

    let req0: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert!(req0["systemInstruction"]["parts"][0]["text"]
        .as_str()
        .is_some());
    assert!(req0["contents"][0]["parts"][0]["text"].as_str().is_some());
    assert!(requests[1]
        .body
        .contains("Counter-Example Violating Contract"));

    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert_eq!(pool.hole_status("abs_impl"), Some(HoleStatus::Verified));
}

#[test]
fn ollama_works_without_api_key_and_decodes_chunked_response() {
    let (base_url, server) = spawn_mock_server(vec![
        MockResponse::json_chunked(&openai_chat_reply("x")),
        MockResponse::json_chunked(&openai_chat_reply("match x < 0 { true => -x, false => x }")),
    ]);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "ollama".to_string(),
        model: Some("qwen2.5-coder:7b".to_string()),
        base_url: Some(base_url),
        api_key_env: None,
        temperature: None,
        timeout_secs: 15,
        max_steps: 3,
    };

    let outcome = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect("ollama self-heal should succeed without API key");
    let requests = server.join().unwrap();

    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert!(
        !requests[0].headers.contains_key("authorization"),
        "ollama must not send Authorization header when no api_key_env is set"
    );
    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert_eq!(pool.hole_status("abs_impl"), Some(HoleStatus::Verified));
}

#[test]
fn missing_api_key_fails_closed() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_MISSING_KEY_XYZ";
    let _guard = EnvVarGuard::remove(key_env);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "openai".to_string(),
        api_key_env: Some(key_env.to_string()),
        ..SolveConfig::default()
    };

    let err = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect_err("missing API key must fail closed");
    let msg = err.to_string();
    assert!(msg.contains(key_env), "error should mention env var: {msg}");
}

#[test]
fn http_401_fails_closed_and_redacts_secret_key() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_401_KEY";
    let secret = "sk-ultra-sensitive-401-secret";
    let _guard = EnvVarGuard::set(key_env, secret);

    let (base_url, server) = spawn_mock_server(vec![MockResponse::raw(
        401,
        "Unauthorized",
        format!("{{\"error\":\"Incorrect API key provided: {secret}\"}}").as_bytes(),
    )]);

    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let config = SolveConfig {
        engine: "openai-compat".to_string(),
        base_url: Some(base_url),
        api_key_env: Some(key_env.to_string()),
        ..SolveConfig::default()
    };

    let err = solve_and_heal_with_config(&mut pool, "abs_impl", &config)
        .expect_err("HTTP 401 must fail closed");
    server.join().unwrap();

    let msg = err.to_string();
    assert!(msg.contains("401"), "error must mention HTTP 401: {msg}");
    assert!(
        !msg.contains(secret),
        "error message MUST NOT leak API key secret: {msg}"
    );
    assert!(msg.contains("[REDACTED]"));
}

#[test]
fn malformed_json_and_missing_text_field_fail_closed() {
    let (base_url_bad_json, server1) =
        spawn_mock_server(vec![MockResponse::raw(200, "OK", b"{ not valid json")]);

    let mut pool1 = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let err1 = solve_and_heal_with_config(
        &mut pool1,
        "abs_impl",
        &SolveConfig {
            engine: "ollama".to_string(),
            base_url: Some(base_url_bad_json),
            ..SolveConfig::default()
        },
    )
    .expect_err("malformed JSON must fail closed");
    server1.join().unwrap();
    assert!(err1.to_string().contains("malformed JSON"));

    let (base_url_missing, server2) = spawn_mock_server(vec![MockResponse::json(
        200,
        "OK",
        &json!({ "choices": [] }),
    )]);

    let mut pool2 = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let err2 = solve_and_heal_with_config(
        &mut pool2,
        "abs_impl",
        &SolveConfig {
            engine: "ollama".to_string(),
            base_url: Some(base_url_missing),
            ..SolveConfig::default()
        },
    )
    .expect_err("missing response text field must fail closed");
    server2.join().unwrap();
    assert!(err2.to_string().contains("missing expected text field"));
}

#[test]
fn unsupported_engine_error_lists_all_seven_canonical_names() {
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let err = solve_and_heal_with_engine(&mut pool, "abs_impl", "nonexistent", 2)
        .expect_err("unsupported engine must fail");
    let msg = err.to_string();
    for name in [
        "mock",
        "codex",
        "openai",
        "anthropic",
        "gemini",
        "ollama",
        "openai-compat",
    ] {
        assert!(
            msg.contains(name),
            "unsupported engine error must list `{name}`: {msg}"
        );
    }
}

#[test]
fn clean_expression_output_handles_fences_and_prose() {
    assert_eq!(
        clean_expression_output("match x < 0 { true => -x, false => x }"),
        "match x < 0 { true => -x, false => x }"
    );
    assert_eq!(
        clean_expression_output("```axiom\nmatch x < 0 { true => -x, false => x }\n```"),
        "match x < 0 { true => -x, false => x }"
    );
    assert_eq!(
        clean_expression_output("Here is the fix:\n```rust\nx + 1\n```\nDone!"),
        "x + 1"
    );
    assert_eq!(clean_expression_output("```\nx + 1\n```"), "x + 1");
    assert_eq!(clean_expression_output("`x + 1`"), "x + 1");
}

#[test]
fn enriched_prompt_renders_types_effects_helpers_locals_and_syntax_rules_without_safe_abs_hint() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        type Fee = | Flat(amount: Decimal) | Free

        effect AuditLog {
            fn record(id: Int, amount: Decimal): ()
        }

        fn min_zero(v: Decimal) -> Decimal
            ensures { result >= 0.0d }
        {
            match v < 0.0d { true => 0.0d, false => v }
        }

        fn charge(acc: Account, fee: Fee) -> Account
            with [AuditLog]
            ensures { result.balance >= 0.0d }
        {
            match fee {
                Fee.Flat(amt) => {
                    let next_bal = acc.balance - amt;
                    ?charge_impl
                },
                Fee.Free => acc,
            }
        }
    "#;

    let pool = AgentTaskPool::from_source(source).expect("parse enriched skeleton");
    let task = pool
        .task_for_hole("charge_impl")
        .expect("charge_impl task")
        .clone();

    let prompt = build_hole_prompt_with_obligations(
        &task,
        Some("Account { id: acc.id, balance: acc.balance - amt }"),
        Some("acc.balance = 5.0d, amt = 10.0d"),
        &[],
    );

    assert!(prompt.contains("Type Definitions:"), "prompt:\n{prompt}");
    assert!(
        prompt.contains("type Account = { id: Int, balance: Decimal }"),
        "prompt:\n{prompt}"
    );
    assert!(
        prompt.contains("type Fee = | Flat(amount: Decimal) | Free"),
        "prompt:\n{prompt}"
    );
    assert!(prompt.contains("Effect Operations:"), "prompt:\n{prompt}");
    assert!(
        prompt.contains("fn record(id: Int, amount: Decimal): ()"),
        "prompt:\n{prompt}"
    );
    assert!(
        prompt.contains("Available Pure Helpers:"),
        "prompt:\n{prompt}"
    );
    assert!(
        prompt.contains("fn min_zero(v: Decimal) -> Decimal"),
        "prompt:\n{prompt}"
    );
    assert!(
        prompt.contains("Local Variables in Scope:"),
        "prompt:\n{prompt}"
    );
    assert!(prompt.contains("amt: Decimal"), "prompt:\n{prompt}");
    assert!(prompt.contains("next_bal: Decimal"), "prompt:\n{prompt}");
    assert!(prompt.contains("Axiom Syntax Rules:"), "prompt:\n{prompt}");
    assert!(prompt.contains("0.0d"), "prompt:\n{prompt}");
    assert!(prompt.contains("Enum.Variant"), "prompt:\n{prompt}");
    assert!(
        prompt.contains("{ ...rec, field: val }"),
        "prompt:\n{prompt}"
    );
    assert!(
        !prompt.contains("match param < 0 { true => -param, false => param }"),
        "hardcoded safe_abs hint must be removed:\n{prompt}"
    );
    assert!(
        prompt.contains("Repair Guidance:"),
        "general repair guidance should be present:\n{prompt}"
    );
}

#[test]
fn patch_hole_in_source_preserves_comments_and_respects_lexical_boundaries() {
    let valid_source = r#"// Top-level doc comment mentioning ?h1
/* Block comment containing ?h1 */
fn helper(x: Int) -> Int {
    let msg = "literal with \"escaped\" quote and ?h1";
    let ignored = ?h10;
    ?h1 // trailing comment for ?h1
}
"#;

    let patched = patch_hole_in_source(valid_source, "h1", "x + 1").expect("patch should succeed");
    assert_eq!(
        patched,
        r#"// Top-level doc comment mentioning ?h1
/* Block comment containing ?h1 */
fn helper(x: Int) -> Int {
    let msg = "literal with \"escaped\" quote and ?h1";
    let ignored = ?h10;
    x + 1 // trailing comment for ?h1
}
"#
    );

    // Zero matches fails closed with UnknownHole
    let err_zero = patch_hole_in_source(valid_source, "missing", "0")
        .expect_err("missing hole must fail closed");
    assert!(matches!(err_zero, PoolError::UnknownHole(ref h) if h == "missing"));

    // Duplicate matches fails closed with CasFailure
    let dup_source = "fn f(x: Int) -> Int { ?h1 + ?h1 }";
    let err_dup =
        patch_hole_in_source(dup_source, "h1", "x").expect_err("duplicate hole must fail closed");
    assert!(matches!(err_dup, PoolError::CasFailure(_)));

    // Malformed replacement fails closed with Parse
    let err_parse = patch_hole_in_source(valid_source, "h1", "if x {")
        .expect_err("invalid replacement syntax must fail closed");
    assert!(matches!(err_parse, PoolError::Parse(_)));

    // Module-escape injection replacement fails closed with Parse
    let err_escape = patch_hole_in_source(valid_source, "h1", "0 } fn injected() -> Int { 1")
        .expect_err("module-escape replacement must fail closed");
    assert!(matches!(err_escape, PoolError::Parse(_)));
}

#[test]
fn both_prompt_modes_redact_credentials_before_measuring_or_sending() {
    use axiom_agent_pool::auto_heal::FeedbackMode;
    use axiom_agent_pool::llm::solve_and_heal_report_with_feedback;
    let _lock = ENV_LOCK.lock().unwrap();
    let key = "AXIOM_LOOPBACK_PROMPT_KEY";
    let _guard = EnvVarGuard::set(key, "local-private-value");
    for mode in [FeedbackMode::Full, FeedbackMode::Compact] {
        let (url, requests) = spawn_mock_server(
            [
                "1 /* sk-private-credential-1234567890 */",
                "0 /* sk-private-credential-0987654321 */",
            ]
            .map(|s| MockResponse::json(200, "OK", &openai_chat_reply(s)))
            .into(),
        );
        let mut pool = AgentTaskPool::from_source(
            "/// local-private-value must not be sent to the worker.
             fn clear() -> Int ensures { result == 0 } { ?body }",
        )
        .unwrap();
        let config = SolveConfig {
            engine: "openai-compat".into(),
            base_url: Some(url),
            max_steps: 2,
            api_key_env: Some(key.into()),
            ..Default::default()
        };
        let outcome =
            solve_and_heal_report_with_feedback(&mut pool, "body", &config, true, mode).unwrap();
        assert!(outcome.success);
        assert_eq!(
            outcome.final_solution.as_deref(),
            Some("0 /* sk-private-credential-0987654321 */")
        );
        let calls = requests.join().unwrap();
        for (step, call) in calls.iter().enumerate() {
            assert!(!call.body.contains("local-private-value"));
            assert!(!call.body.contains("sk-private-credential"));
            let body: serde_json::Value = serde_json::from_str(&call.body).unwrap();
            let messages = body["messages"].as_array().unwrap();
            let actual = messages
                .iter()
                .map(|m| m["content"].as_str().unwrap().len())
                .sum::<usize>();
            assert_eq!(actual, outcome.prompt_bytes[step]);
        }
        assert!(calls[1].body.contains("[REDACTED]"));
        assert!(!serde_json::to_string(&outcome)
            .unwrap()
            .contains("sk-private-credential"));
    }
}

#[test]
fn compact_repair_keeps_models_separate_and_omits_whole_long_expressions() {
    use axiom_agent_pool::auto_heal::FeedbackMode;
    use axiom_agent_pool::llm::solve_and_heal_report_with_feedback;
    let candidate = format!("1 /*{}*/", "long-note".repeat(500));
    let (url, requests) = spawn_mock_server(
        [candidate.as_str(), "0"]
            .map(|text| MockResponse::json(200, "OK", &openai_chat_reply(text)))
            .into(),
    );
    let mut pool = AgentTaskPool::from_source(
        "fn repair(x: Int) -> Int
         requires { x == 9223372036854775807 || x == -9007199254740993 }
         ensures { result == 0 || x > 0, result == 0 || x < 0 } { ?body }",
    )
    .unwrap();
    let config = SolveConfig {
        engine: "ollama".into(),
        base_url: Some(url),
        max_steps: 2,
        ..Default::default()
    };
    let outcome = solve_and_heal_report_with_feedback(
        &mut pool,
        "body",
        &config,
        true,
        FeedbackMode::Compact,
    )
    .unwrap();
    assert!(
        outcome.success && pool.assemble_verified_module().is_ok(),
        "{outcome:?}"
    );
    let requests = requests.join().unwrap();
    let body: serde_json::Value = serde_json::from_str(&requests[1].body).unwrap();
    let prompt = body["messages"][1]["content"].as_str().unwrap();
    let system = body["messages"][0]["content"].as_str().unwrap();
    assert_eq!(outcome.prompt_bytes[1], system.len() + prompt.len());
    assert!(prompt.contains("?body") && prompt.contains("result == 0 || x > 0"));
    let (_, failures) = prompt.split_once("repair::ensures_0").unwrap();
    let (first, second) = failures.split_once("repair::ensures_1").unwrap();
    assert!(first.contains("EnsuresClause(0)") && first.contains("x = -9007199254740993 (Int)"));
    assert!(!first.contains("9223372036854775807"));
    assert!(
        second.contains("EnsuresClause(1)") && second.contains("x = 9223372036854775807 (Int)")
    );
    assert!(prompt.contains("expression omitted") && !prompt.contains("long-note"));
}

#[test]
fn exact_feedback_preserves_independent_inputs_in_the_next_request() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key = "AXIOM_TEST_REPLAY_KEY";
    let _guard = EnvVarGuard::set(key, "local-replay-test-secret");
    let (base_url, server) = spawn_mock_server(vec![
        MockResponse::json(200, "OK", &openai_chat_reply("1")),
        MockResponse::json(200, "OK", &openai_chat_reply("0")),
    ]);
    let mut pool = AgentTaskPool::from_source(
        "fn repair(x: Int, money: Decimal) -> Int
        requires { x == 9007199254740993 || x == -9007199254740993, money == -1.234567d }
        ensures { result == 0 || x > 0, result == 0 || x < 0 } { ?body }",
    )
    .unwrap();
    let outcome = solve_and_heal_with_config(
        &mut pool,
        "body",
        &SolveConfig {
            engine: "openai-compat".into(),
            model: Some("test".into()),
            base_url: Some(base_url),
            api_key_env: Some(key.into()),
            temperature: Some(0.0),
            timeout_secs: 15,
            max_steps: 2,
        },
    )
    .unwrap();
    assert!(outcome.success);
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 2);
    let request: serde_json::Value = serde_json::from_str(&requests[1].body).unwrap();
    let prompt = request["messages"][1]["content"].as_str().unwrap();
    assert!(!prompt.contains("local-replay-test-secret"));
    let (_, failed) = prompt.split_once("repair::ensures_0").unwrap();
    let (first, second) = failed.split_once("repair::ensures_1").unwrap();
    assert!(
        first.contains("x = -9007199254740993 (Int)")
            && second.contains("x = 9007199254740993 (Int)"),
        "{prompt}"
    );
    for ob in [first, second] {
        assert!(ob.contains("money = -1234567 (DecimalMicros)"));
    }
}

#[test]
fn provider_echo_never_enters_repair_history() {
    let _lock = ENV_LOCK.lock().unwrap();
    let key_env = "AXIOM_TEST_ECHO_KEY";
    let secret = "opaque-value-35216";
    let _guard = EnvVarGuard::set(key_env, secret);
    let (base_url, server) = spawn_mock_server(vec![MockResponse::json(
        200,
        "OK",
        &openai_chat_reply(&format!("f(\"multi\n{secret}\" 2)")),
    )]);
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
    let outcome = solve_and_heal_with_config(
        &mut pool,
        "abs_impl",
        &SolveConfig {
            engine: "openai-compat".into(),
            base_url: Some(base_url),
            api_key_env: Some(key_env.into()),
            max_steps: 1,
            ..Default::default()
        },
    );
    server.join().unwrap();
    assert!(outcome.is_err());
    assert!(!format!("{outcome:?}").contains(secret));
}
