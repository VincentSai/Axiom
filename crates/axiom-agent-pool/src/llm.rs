//! Universal, zero-new-dependency LLM provider engine for Axiom's SMT-guided auto-heal loop.
//!
//! Supports `openai`, `anthropic`, `gemini`, `ollama`, and `openai-compat` (aliases `http`, `custom`)
//! alongside the built-in `mock` and `codex` engines.
//!
//! Transport layer:
//! - `http://...`: pure-Rust `std::net::TcpStream` HTTP/1.1 POST client (supports `Content-Length`
//!   and `Transfer-Encoding: chunked`).
//! - `https://...`: invokes OS `curl` (`curl.exe` on Windows, `curl` on Unix) passing URL and
//!   headers securely over stdin `--config -` (never in `argv`) and the JSON payload via an
//!   auto-deleted temp file.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auto_heal::{
    clean_expression_output, run_prompt_repair, solve_and_heal_codex, solve_and_heal_mock,
    AutoHealOutcome, FeedbackMode, RepairOptions, TokenUsage,
};
use crate::{AgentTaskPool, PoolError};

/// All canonical engine names accepted by [`solve_and_heal_with_config`].
pub const AVAILABLE_ENGINES: &str = "mock, codex, openai, anthropic, gemini, ollama, openai-compat";

const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1/chat/completions";
const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";

const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com/v1/messages";
const DEFAULT_ANTHROPIC_MODEL: &str = "claude-sonnet-4-20250514";
const ANTHROPIC_VERSION: &str = "2023-06-01";

const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";
const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

const DEFAULT_OLLAMA_BASE_URL: &str = "http://127.0.0.1:11434/v1/chat/completions";
const DEFAULT_OLLAMA_MODEL: &str = "qwen2.5-coder:7b";

const DEFAULT_OPENAI_COMPAT_MODEL: &str = "gpt-4o-mini";

const SYSTEM_PROMPT: &str = "\
You are an expert formal verification coding agent writing pure expressions in the Axiom language.
Output ONLY the raw pure Axiom expression to fill the hole. Do NOT wrap with `fn`, do NOT use `return`, do NOT include explanations, markdown code blocks, or extra text.

Axiom Expression Syntax Cheat Sheet:
- Conditionals: `if cond { a } else { b }` (braces `{ ... }` and `else` are ALWAYS required; NEVER write `if ... then ...` or `cond ? a : b`).
- Pattern matching: `match x { Pat => expr, _ => fallback }` (dot syntax for enum variants: `Enum.Variant(v)`, `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`). `match` takes a SINGLE value (NO tuple matching `match (a, b)` — use nested `match a { ... => match b { ... } }`); do NOT destructure records in `match` (`match v { Type { a, b } => ... }` is invalid — access record fields with dot syntax `v.a`, `v.b`).
- Decimal literals: require `d` suffix (`0.0d`, `100.0d`). NEVER mix `Decimal` with `Float`, and NEVER mix `Decimal` with `Int` in `+`, `-`, `%` (only `*` and `/` allow `Decimal`/`Int` scaling).
- Records: construct `Type { field: val }`; immutable update `{ ...base, field: val }` or `Type { ...base, field: val }`.
- Blocks: `{ let a = e1; tail_expr }` (no loops, no mutation).
- Lists & quantifiers: `[a, b]`, `len(xs)`, `xs[i]`, `push(xs, v)`, `concat(xs, ys)`, `forall i in start..end { pred }`.
- Overflow-safe scaled division: `mul_div_floor(a, b, c)` computes exact `floor(a * b / c)` for `Int` or `Decimal` `a` (with `Int` `b`, `c`, requiring `c > 0`), returning the same type as `a`.";

const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_ERROR_BODY_CHARS: usize = 500;
const ANTHROPIC_MAX_TOKENS: u32 = 1024;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Supported remote and local HTTP/HTTPS LLM providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LlmProvider {
    OpenAi,
    Anthropic,
    Gemini,
    Ollama,
    OpenAiCompat,
}

impl LlmProvider {
    /// Parse an engine name into an [`LlmProvider`].
    ///
    /// Accepts `"openai"`, `"anthropic"`, `"gemini"`, `"ollama"`, and `"openai-compat"`
    /// (plus aliases `"http"` and `"custom"`).
    pub fn parse(engine: &str) -> Option<Self> {
        match engine.trim().to_ascii_lowercase().as_str() {
            "openai" => Some(Self::OpenAi),
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            "ollama" => Some(Self::Ollama),
            "openai-compat" | "http" | "custom" => Some(Self::OpenAiCompat),
            _ => None,
        }
    }

    /// Canonical engine identifier string.
    pub fn canonical_name(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Ollama => "ollama",
            Self::OpenAiCompat => "openai-compat",
        }
    }

    fn default_model(self) -> &'static str {
        match self {
            Self::OpenAi => DEFAULT_OPENAI_MODEL,
            Self::Anthropic => DEFAULT_ANTHROPIC_MODEL,
            Self::Gemini => DEFAULT_GEMINI_MODEL,
            Self::Ollama => DEFAULT_OLLAMA_MODEL,
            Self::OpenAiCompat => DEFAULT_OPENAI_COMPAT_MODEL,
        }
    }
}

/// Configuration for running an auto-heal solve loop against any supported engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SolveConfig {
    pub engine: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    pub temperature: Option<f32>,
    pub timeout_secs: u64,
    pub max_steps: usize,
}

impl Default for SolveConfig {
    fn default() -> Self {
        Self {
            engine: "mock".to_string(),
            model: None,
            base_url: None,
            api_key_env: None,
            temperature: None,
            timeout_secs: 60,
            max_steps: 3,
        }
    }
}

/// Resolved request parameters for a single LLM provider configuration.
struct ResolvedProviderConfig {
    provider: LlmProvider,
    endpoint_url: String,
    model: String,
    api_key: Option<String>,
    headers: Vec<(String, String)>,
    temperature: Option<f32>,
    timeout: Duration,
}

/// Parsed `http://` or `https://` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl {
    is_https: bool,
    host: String,
    host_header: String,
    port: u16,
    target: String,
    path: String,
    has_query: bool,
}

/// RAII wrapper that deletes a temporary file on drop.
struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn create(prefix: &str, bytes: &[u8]) -> Result<Self, PoolError> {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();

        for _ in 0..16 {
            let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("axiom-llm-{prefix}-{pid}-{nanos}-{seq}.tmp"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&path) {
                Ok(mut file) => {
                    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
                        let _ = std::fs::remove_file(&path);
                        return Err(PoolError::CasFailure(format!(
                            "failed to write temporary LLM payload file: {err}"
                        )));
                    }
                    return Ok(Self { path });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(PoolError::CasFailure(format!(
                        "failed to create temporary LLM file: {err}"
                    )));
                }
            }
        }

        Err(PoolError::CasFailure(
            "failed to allocate unique temporary LLM file".to_string(),
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Run the SMT counterexample-guided auto-heal loop with a full [`SolveConfig`].
///
/// Supports `"mock"`, `"codex"`, `"openai"`, `"anthropic"`, `"gemini"`, `"ollama"`,
/// and `"openai-compat"` (aliases `"http"`, `"custom"`).
pub fn solve_and_heal_with_config(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    config: &SolveConfig,
) -> Result<AutoHealOutcome, PoolError> {
    solve_and_heal_with_options(pool, hole_id, config, true)
}

pub fn solve_and_heal_with_options(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    config: &SolveConfig,
    enhance: bool,
) -> Result<AutoHealOutcome, PoolError> {
    let outcome = solve_and_heal_report(pool, hole_id, config, enhance)?;
    if let Some(reason) = outcome.infrastructure_error {
        return Err(PoolError::CasFailure(reason));
    }
    Ok(outcome)
}

/// Preserve call and usage accounting even when a model or verifier stops mid-run.
/// Configuration errors before the first request still return a pool error.
pub fn solve_and_heal_report(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    config: &SolveConfig,
    enhance: bool,
) -> Result<AutoHealOutcome, PoolError> {
    solve_and_heal_report_with_feedback(pool, hole_id, config, enhance, FeedbackMode::Full)
}

/// Render subsequent requests in the selected mode while preserving the first prompt.
pub fn solve_and_heal_report_with_feedback(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    config: &SolveConfig,
    enhance: bool,
    mode: FeedbackMode,
) -> Result<AutoHealOutcome, PoolError> {
    let task = pool
        .task_for_hole(hole_id)
        .cloned()
        .ok_or_else(|| PoolError::UnknownHole(hole_id.to_string()))?;

    let secrets = [
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AXIOM_LLM_API_KEY",
        "DEEPSEEK_API_KEY",
        "OPENROUTER_API_KEY",
    ]
    .into_iter()
    .chain(config.api_key_env.as_deref().map(str::trim))
    .filter_map(read_nonempty_env)
    .collect();
    let options = RepairOptions {
        max_steps: config.max_steps,
        enhance,
        mode,
        secrets,
    };
    let engine = config.engine.trim();
    match engine.to_ascii_lowercase().as_str() {
        "mock" => solve_and_heal_mock(pool, hole_id, &task, options),
        "codex" => solve_and_heal_codex(pool, hole_id, options),
        _ => {
            let provider = LlmProvider::parse(engine).ok_or_else(|| {
                PoolError::CasFailure(format!(
                    "unsupported auto-heal engine `{engine}` (available: {AVAILABLE_ENGINES})"
                ))
            })?;
            solve_and_heal_llm(pool, hole_id, provider, config, options)
        }
    }
}

fn solve_and_heal_llm(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    provider: LlmProvider,
    config: &SolveConfig,
    options: RepairOptions,
) -> Result<AutoHealOutcome, PoolError> {
    let resolved = resolve_provider_config(provider, config)?;

    run_prompt_repair(
        pool,
        hole_id,
        options,
        SYSTEM_PROMPT,
        |_, user_prompt, usage| {
            let raw_response = call_llm_provider(&resolved, SYSTEM_PROMPT, user_prompt, usage)?;
            if resolved
                .api_key
                .as_deref()
                .is_some_and(|key| !key.is_empty() && raw_response.contains(key))
            {
                return Err(PoolError::CasFailure(
                    "Provider response contained a configured credential and was discarded.".into(),
                ));
            }
            let candidate = clean_expression_output(&raw_response);
            if candidate.is_empty() {
                return Err(PoolError::CasFailure(format!(
                    "LLM provider `{}` returned an empty expression",
                    resolved.provider.canonical_name()
                )));
            }
            Ok(candidate)
        },
    )
}

fn read_nonempty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty())
}

fn non_empty_trimmed(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn resolve_api_key(
    provider: LlmProvider,
    api_key_env: &Option<String>,
) -> Result<Option<String>, PoolError> {
    if let Some(env_name) = non_empty_trimmed(api_key_env) {
        return read_nonempty_env(&env_name).map(Some).ok_or_else(|| {
            PoolError::CasFailure(format!(
                "missing API key for provider `{}`: environment variable `{env_name}` is not set",
                provider.canonical_name()
            ))
        });
    }

    match provider {
        LlmProvider::OpenAi => read_nonempty_env("OPENAI_API_KEY")
            .or_else(|| read_nonempty_env("AXIOM_LLM_API_KEY"))
            .map(Some)
            .ok_or_else(|| {
                PoolError::CasFailure(
                    "missing API key for provider `openai`: set `OPENAI_API_KEY` or `AXIOM_LLM_API_KEY`"
                        .to_string(),
                )
            }),
        LlmProvider::Anthropic => read_nonempty_env("ANTHROPIC_API_KEY")
            .or_else(|| read_nonempty_env("AXIOM_LLM_API_KEY"))
            .map(Some)
            .ok_or_else(|| {
                PoolError::CasFailure(
                    "missing API key for provider `anthropic`: set `ANTHROPIC_API_KEY` or `AXIOM_LLM_API_KEY`"
                        .to_string(),
                )
            }),
        LlmProvider::Gemini => read_nonempty_env("GEMINI_API_KEY")
            .or_else(|| read_nonempty_env("GOOGLE_API_KEY"))
            .or_else(|| read_nonempty_env("AXIOM_LLM_API_KEY"))
            .map(Some)
            .ok_or_else(|| {
                PoolError::CasFailure(
                    "missing API key for provider `gemini`: set `GEMINI_API_KEY`, `GOOGLE_API_KEY`, or `AXIOM_LLM_API_KEY`"
                        .to_string(),
                )
            }),
        LlmProvider::Ollama => Ok(None),
        LlmProvider::OpenAiCompat => Ok(read_nonempty_env("AXIOM_LLM_API_KEY")),
    }
}

fn resolve_provider_config(
    provider: LlmProvider,
    config: &SolveConfig,
) -> Result<ResolvedProviderConfig, PoolError> {
    let model = non_empty_trimmed(&config.model)
        .or_else(|| read_nonempty_env("AXIOM_LLM_MODEL"))
        .unwrap_or_else(|| provider.default_model().to_string());

    let api_key = resolve_api_key(provider, &config.api_key_env)?;

    let raw_base_url =
        non_empty_trimmed(&config.base_url).or_else(|| read_nonempty_env("AXIOM_LLM_BASE_URL"));

    let endpoint_url = build_endpoint_url(provider, raw_base_url.as_deref(), &model)?;
    // Validate URL syntax and safety upfront before sending any request.
    let _ = parse_url(&endpoint_url)?;

    let mut headers = Vec::new();
    match provider {
        LlmProvider::OpenAi | LlmProvider::Ollama | LlmProvider::OpenAiCompat => {
            if let Some(ref key) = api_key {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
            }
        }
        LlmProvider::Anthropic => {
            if let Some(ref key) = api_key {
                headers.push(("x-api-key".to_string(), key.clone()));
            }
            headers.push((
                "anthropic-version".to_string(),
                ANTHROPIC_VERSION.to_string(),
            ));
        }
        LlmProvider::Gemini => {
            if let Some(ref key) = api_key {
                headers.push(("x-goog-api-key".to_string(), key.clone()));
            }
        }
    }

    for (name, value) in &headers {
        validate_header(name, value)?;
    }

    let timeout = Duration::from_secs(config.timeout_secs.max(1));

    Ok(ResolvedProviderConfig {
        provider,
        endpoint_url,
        model,
        api_key,
        headers,
        temperature: config.temperature,
        timeout,
    })
}

fn build_endpoint_url(
    provider: LlmProvider,
    base_url: Option<&str>,
    model: &str,
) -> Result<String, PoolError> {
    let raw = match (provider, base_url) {
        (_, Some(url)) => url.trim(),
        (LlmProvider::OpenAi, None) => return Ok(DEFAULT_OPENAI_BASE_URL.to_string()),
        (LlmProvider::Anthropic, None) => return Ok(DEFAULT_ANTHROPIC_BASE_URL.to_string()),
        (LlmProvider::Gemini, None) => DEFAULT_GEMINI_BASE_URL,
        (LlmProvider::Ollama, None) => return Ok(DEFAULT_OLLAMA_BASE_URL.to_string()),
        (LlmProvider::OpenAiCompat, None) => {
            return Err(PoolError::CasFailure(
                "provider `openai-compat` requires `base_url` or `AXIOM_LLM_BASE_URL` to be set"
                    .to_string(),
            ));
        }
    };

    if matches!(provider, LlmProvider::Gemini) {
        if raw.contains(":generateContent") {
            return Ok(raw.to_string());
        }
        let parsed = parse_url(raw)?;
        let base = raw.trim_end_matches('/');
        let path_trimmed = parsed.path.trim_end_matches('/');
        if path_trimmed.ends_with("/v1beta") {
            return Ok(format!("{base}/models/{model}:generateContent"));
        }
        return Ok(format!("{base}/v1beta/models/{model}:generateContent"));
    }

    let parsed = parse_url(raw)?;
    if parsed.has_query {
        return Ok(raw.to_string());
    }

    let base = raw.trim_end_matches('/');
    let path_trimmed = parsed.path.trim_end_matches('/');

    match provider {
        LlmProvider::OpenAi | LlmProvider::Ollama | LlmProvider::OpenAiCompat => {
            if path_trimmed.is_empty() {
                Ok(format!("{base}/v1/chat/completions"))
            } else if path_trimmed.ends_with("/v1") {
                Ok(format!("{base}/chat/completions"))
            } else {
                Ok(raw.to_string())
            }
        }
        LlmProvider::Anthropic => {
            if path_trimmed.is_empty() {
                Ok(format!("{base}/v1/messages"))
            } else if path_trimmed.ends_with("/v1") {
                Ok(format!("{base}/messages"))
            } else {
                Ok(raw.to_string())
            }
        }
        LlmProvider::Gemini => unreachable!(),
    }
}

fn validate_no_control_chars(label: &str, value: &str) -> Result<(), PoolError> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(PoolError::CasFailure(format!(
            "invalid {label}: contains forbidden control character"
        )));
    }
    Ok(())
}

fn validate_header(name: &str, value: &str) -> Result<(), PoolError> {
    validate_no_control_chars("HTTP header name", name)?;
    validate_no_control_chars("HTTP header value", value)?;
    if name.contains(':') || name.trim().is_empty() {
        return Err(PoolError::CasFailure(format!(
            "invalid HTTP header name `{name}`"
        )));
    }
    Ok(())
}

fn parse_url(raw: &str) -> Result<ParsedUrl, PoolError> {
    let trimmed = raw.trim();
    validate_no_control_chars("URL", trimmed)?;

    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(PoolError::CasFailure(format!(
            "invalid LLM endpoint URL `{trimmed}`: scheme must be http:// or https://"
        )));
    };

    let (authority, target) = match rest.find('/') {
        Some(idx) => {
            let path_and_query = &rest[idx..];
            let no_frag = path_and_query.split('#').next().unwrap_or(path_and_query);
            (&rest[..idx], no_frag.to_string())
        }
        None => match rest.find('?') {
            Some(idx) => {
                let query = rest[idx..].split('#').next().unwrap_or(&rest[idx..]);
                (&rest[..idx], format!("/{query}"))
            }
            None => {
                let host_part = rest.split('#').next().unwrap_or(rest);
                (host_part, "/".to_string())
            }
        },
    };

    let (host, port, host_header) = parse_authority(authority, is_https)?;
    let (path, has_query) = match target.split_once('?') {
        Some((p, _)) => (p.to_string(), true),
        None => (target.clone(), false),
    };

    Ok(ParsedUrl {
        is_https,
        host,
        host_header,
        port,
        target,
        path,
        has_query,
    })
}

fn parse_authority(authority: &str, is_https: bool) -> Result<(String, u16, String), PoolError> {
    if authority.is_empty() || authority.contains('@') {
        return Err(PoolError::CasFailure(
            "invalid LLM endpoint URL: empty host or unsupported userinfo".to_string(),
        ));
    }

    let default_port = if is_https { 443 } else { 80 };

    let (host, port, bracketed) = if let Some(after_open) = authority.strip_prefix('[') {
        let close_idx = after_open.find(']').ok_or_else(|| {
            PoolError::CasFailure("invalid LLM endpoint URL: unclosed IPv6 literal".to_string())
        })?;
        let ipv6 = &after_open[..close_idx];
        let remainder = &after_open[close_idx + 1..];
        let port = if remainder.is_empty() {
            default_port
        } else if let Some(port_str) = remainder.strip_prefix(':') {
            parse_port(port_str)?
        } else {
            return Err(PoolError::CasFailure(
                "invalid LLM endpoint URL: malformed IPv6 authority".to_string(),
            ));
        };
        (ipv6.to_string(), port, true)
    } else if let Some((h, port_str)) = authority.split_once(':') {
        (h.to_string(), parse_port(port_str)?, false)
    } else {
        (authority.to_string(), default_port, false)
    };

    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(PoolError::CasFailure(
            "invalid LLM endpoint URL: missing or malformed host".to_string(),
        ));
    }

    let host_base = if bracketed {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let host_header = if port == default_port {
        host_base
    } else {
        format!("{host_base}:{port}")
    };

    Ok((host, port, host_header))
}

fn parse_port(port_str: &str) -> Result<u16, PoolError> {
    let port = port_str.parse::<u16>().map_err(|_| {
        PoolError::CasFailure(format!(
            "invalid LLM endpoint URL: invalid port `{port_str}`"
        ))
    })?;
    if port == 0 {
        return Err(PoolError::CasFailure(
            "invalid LLM endpoint URL: port must be between 1 and 65535".to_string(),
        ));
    }
    Ok(port)
}

fn build_request_body(
    config: &ResolvedProviderConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<Vec<u8>, PoolError> {
    let body = match config.provider {
        LlmProvider::OpenAi | LlmProvider::Ollama | LlmProvider::OpenAiCompat => {
            let mut obj = json!({
                "model": config.model,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_prompt }
                ]
            });
            if let Some(temp) = config.temperature {
                obj["temperature"] = json!(temp);
            }
            obj
        }
        LlmProvider::Anthropic => {
            let mut obj = json!({
                "model": config.model,
                "max_tokens": ANTHROPIC_MAX_TOKENS,
                "system": system_prompt,
                "messages": [
                    { "role": "user", "content": user_prompt }
                ]
            });
            if let Some(temp) = config.temperature {
                obj["temperature"] = json!(temp);
            }
            obj
        }
        LlmProvider::Gemini => {
            let mut obj = json!({
                "systemInstruction": {
                    "parts": [{ "text": system_prompt }]
                },
                "contents": [
                    {
                        "role": "user",
                        "parts": [{ "text": user_prompt }]
                    }
                ]
            });
            if let Some(temp) = config.temperature {
                obj["generationConfig"] = json!({ "temperature": temp });
            }
            obj
        }
    };

    serde_json::to_vec(&body).map_err(|err| {
        PoolError::CasFailure(format!("failed to serialize LLM request payload: {err}"))
    })
}

fn call_llm_provider(
    config: &ResolvedProviderConfig,
    system_prompt: &str,
    user_prompt: &str,
    usage: &mut TokenUsage,
) -> Result<String, PoolError> {
    let payload = build_request_body(config, system_prompt, user_prompt)?;
    let parsed_url = parse_url(&config.endpoint_url)?;

    let (status, body) = if parsed_url.is_https {
        http_post_https_via_curl(
            &config.endpoint_url,
            &config.headers,
            &payload,
            config.timeout,
            config.api_key.as_deref(),
        )?
    } else {
        http_post_plain_tcp(
            &parsed_url,
            &config.headers,
            &payload,
            config.timeout,
            config.api_key.as_deref(),
        )?
    };

    // Even interrupted requests can carry billable usage. Never extract an
    // expression until both HTTP status and completion markers are checked.
    let response = serde_json::from_slice::<Value>(&body);
    if let Ok(json) = &response {
        *usage = response_usage(config.provider, json);
    }
    if !(200..300).contains(&status) {
        let raw_text = String::from_utf8_lossy(&body);
        let sanitized = sanitize_error_text(&raw_text, config.api_key.as_deref());
        return Err(PoolError::CasFailure(format!(
            "LLM provider `{}` returned HTTP {status}: {sanitized}",
            config.provider.canonical_name()
        )));
    }

    let response_json = response.map_err(|err| {
        let sanitized = sanitize_error_text(&err.to_string(), config.api_key.as_deref());
        PoolError::CasFailure(format!(
            "LLM provider `{}` returned malformed JSON: {sanitized}",
            config.provider.canonical_name()
        ))
    })?;

    // Some compatible endpoints omit the finish marker. An explicit marker
    // must indicate a complete response even when the text happens to parse.
    let complete = match config.provider {
        LlmProvider::Anthropic => response_json
            .get("stop_reason")
            .is_none_or(|r| matches!(r.as_str(), Some("end_turn" | "stop_sequence"))),
        LlmProvider::Gemini => response_json
            .pointer("/candidates/0/finishReason")
            .is_none_or(|r| r == "STOP"),
        _ => {
            response_json
                .pointer("/choices/0/finish_reason")
                .is_none_or(|r| r == "stop")
                && response_json
                    .pointer("/choices/0/message/refusal")
                    .is_none_or(Value::is_null)
        }
    };
    if !complete
        || response_json
            .get("error")
            .is_some_and(|error| !error.is_null())
    {
        return Err(PoolError::CasFailure(
            "Provider returned an incomplete or refused response".into(),
        ));
    }

    extract_response_text(config.provider, &response_json).ok_or_else(|| {
        PoolError::CasFailure(format!(
            "LLM provider `{}` response JSON is missing expected text field",
            config.provider.canonical_name()
        ))
    })
}

fn response_usage(provider: LlmProvider, response: &Value) -> TokenUsage {
    let (data, input, output, total) = match provider {
        LlmProvider::Gemini => (
            &response["usageMetadata"],
            "promptTokenCount",
            "candidatesTokenCount",
            "totalTokenCount",
        ),
        LlmProvider::Anthropic => (
            &response["usage"],
            "input_tokens",
            "output_tokens",
            "total_tokens",
        ),
        _ => (
            &response["usage"],
            "prompt_tokens",
            "completion_tokens",
            "total_tokens",
        ),
    };
    if [input, output, total]
        .iter()
        .any(|&key| !data[key].is_null() && !data[key].is_u64())
    {
        return TokenUsage::default();
    }
    let prompt_tokens = data[input].as_u64();
    let completion_tokens = data[output].as_u64();
    let Some(sum) = prompt_tokens
        .unwrap_or(0)
        .checked_add(completion_tokens.unwrap_or(0))
    else {
        return TokenUsage::default();
    };
    let total_tokens = data[total].as_u64();
    if total_tokens.is_some_and(|n| n < sum) {
        return TokenUsage::default();
    }
    // Some providers include additional tokens in the total. In that case
    // the breakdown is incomplete, and only the reported total is reliable.
    if prompt_tokens.is_none()
        || completion_tokens.is_none()
        || total_tokens.is_some_and(|n| n > sum)
    {
        return TokenUsage {
            total_tokens,
            ..Default::default()
        };
    }
    TokenUsage {
        prompt_tokens,
        completion_tokens,
        total_tokens: Some(sum),
    }
}

fn extract_response_text(provider: LlmProvider, value: &Value) -> Option<String> {
    match provider {
        LlmProvider::OpenAi | LlmProvider::Ollama | LlmProvider::OpenAiCompat => value
            .get("choices")?
            .as_array()?
            .first()?
            .get("message")?
            .get("content")?
            .as_str()
            .map(ToOwned::to_owned),
        LlmProvider::Anthropic => {
            let blocks = value.get("content")?.as_array()?;
            if let Some(text) = blocks.iter().find_map(|block| {
                if block.get("type").and_then(Value::as_str) == Some("text") {
                    block.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            }) {
                return Some(text.to_string());
            }
            blocks
                .iter()
                .find_map(|block| block.get("text").and_then(Value::as_str))
                .map(ToOwned::to_owned)
        }
        LlmProvider::Gemini => value
            .get("candidates")?
            .as_array()?
            .first()?
            .get("content")?
            .get("parts")?
            .as_array()?
            .iter()
            .find_map(|part| part.get("text").and_then(Value::as_str))
            .map(ToOwned::to_owned),
    }
}

fn sanitize_error_text(text: &str, secret: Option<&str>) -> String {
    let redacted = match secret {
        Some(key) if !key.is_empty() => text.replace(key, "[REDACTED]"),
        _ => text.to_string(),
    };
    let single_line = redacted.replace(['\r', '\n'], " ");
    let trimmed = single_line.trim();
    if trimmed.chars().count() <= MAX_ERROR_BODY_CHARS {
        trimmed.to_string()
    } else {
        let truncated: String = trimmed.chars().take(MAX_ERROR_BODY_CHARS).collect();
        format!("{truncated}...")
    }
}

fn http_post_plain_tcp(
    url: &ParsedUrl,
    headers: &[(String, String)],
    payload: &[u8],
    timeout: Duration,
    secret: Option<&str>,
) -> Result<(u16, Vec<u8>), PoolError> {
    let addrs = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|err| {
            PoolError::CasFailure(format!(
                "failed to resolve LLM host `{}`: {}",
                url.host,
                sanitize_error_text(&err.to_string(), secret)
            ))
        })?;

    let mut last_err = None;
    let mut stream = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(err) => last_err = Some(err),
        }
    }

    let mut stream = stream.ok_or_else(|| {
        let reason = last_err
            .map(|e| sanitize_error_text(&e.to_string(), secret))
            .unwrap_or_else(|| "no resolved addresses".to_string());
        PoolError::CasFailure(format!(
            "failed to connect to LLM endpoint `{}`:{}: {reason}",
            url.host, url.port
        ))
    })?;

    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut request = String::new();
    request.push_str(&format!("POST {} HTTP/1.1\r\n", url.target));
    request.push_str(&format!("Host: {}\r\n", url.host_header));
    request.push_str("Content-Type: application/json\r\n");
    request.push_str("Accept: application/json\r\n");
    request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    request.push_str("Connection: close\r\n");
    for (name, value) in headers {
        validate_header(name, value)?;
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");

    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.write_all(payload))
        .and_then(|()| stream.flush())
        .map_err(|err| {
            PoolError::CasFailure(format!(
                "failed to send HTTP request to LLM endpoint: {}",
                sanitize_error_text(&err.to_string(), secret)
            ))
        })?;

    let mut raw_response = Vec::new();
    stream
        .take((MAX_RESPONSE_BYTES as u64) + 1)
        .read_to_end(&mut raw_response)
        .map_err(|err| {
            PoolError::CasFailure(format!(
                "failed to read HTTP response from LLM endpoint: {}",
                sanitize_error_text(&err.to_string(), secret)
            ))
        })?;

    if raw_response.len() > MAX_RESPONSE_BYTES {
        return Err(PoolError::CasFailure(
            "LLM HTTP response exceeded maximum allowed size".to_string(),
        ));
    }

    parse_http_response(&raw_response)
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>), PoolError> {
    let (head_bytes, body_bytes) = split_http_head_body(raw)?;
    let head = std::str::from_utf8(head_bytes).map_err(|_| {
        PoolError::CasFailure("LLM HTTP response headers are not valid UTF-8".to_string())
    })?;

    let mut lines = head.split('\n').map(|line| line.trim_end_matches('\r'));
    let status_line = lines.next().ok_or_else(|| {
        PoolError::CasFailure("LLM HTTP response is missing status line".to_string())
    })?;

    let mut status_parts = status_line.split_whitespace();
    let version = status_parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(PoolError::CasFailure(format!(
            "invalid HTTP response status line `{status_line}`"
        )));
    }
    let status_code = status_parts
        .next()
        .ok_or_else(|| {
            PoolError::CasFailure(format!(
                "missing HTTP status code in status line `{status_line}`"
            ))
        })?
        .parse::<u16>()
        .map_err(|_| {
            PoolError::CasFailure(format!(
                "invalid HTTP status code in status line `{status_line}`"
            ))
        })?;

    let mut is_chunked = false;
    let mut content_length: Option<usize> = None;

    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let lower_name = name.trim().to_ascii_lowercase();
            let trimmed_value = value.trim();
            if lower_name == "transfer-encoding"
                && trimmed_value.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            } else if lower_name == "content-length" {
                content_length = Some(trimmed_value.parse::<usize>().map_err(|_| {
                    PoolError::CasFailure(format!(
                        "invalid Content-Length header `{trimmed_value}`"
                    ))
                })?);
            }
        }
    }

    let decoded_body = if is_chunked {
        decode_chunked_body(body_bytes)?
    } else if let Some(expected_len) = content_length {
        if body_bytes.len() < expected_len {
            return Err(PoolError::CasFailure(format!(
                "truncated HTTP response body: expected {expected_len} bytes, got {}",
                body_bytes.len()
            )));
        }
        body_bytes[..expected_len].to_vec()
    } else {
        body_bytes.to_vec()
    };

    Ok((status_code, decoded_body))
}

fn split_http_head_body(raw: &[u8]) -> Result<(&[u8], &[u8]), PoolError> {
    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        return Ok((&raw[..pos], &raw[pos + 4..]));
    }
    if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
        return Ok((&raw[..pos], &raw[pos + 2..]));
    }
    Err(PoolError::CasFailure(
        "malformed HTTP response: missing header/body separator".to_string(),
    ))
}

fn decode_chunked_body(data: &[u8]) -> Result<Vec<u8>, PoolError> {
    let mut out = Vec::new();
    let mut pos = 0;

    loop {
        let line_end_rel = data[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(|| {
                PoolError::CasFailure(
                    "malformed chunked HTTP response: unterminated chunk size line".to_string(),
                )
            })?;
        let raw_line = &data[pos..pos + line_end_rel];
        let trimmed_line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        let size_token = trimmed_line
            .split(|&b| b == b';')
            .next()
            .unwrap_or(trimmed_line);
        let size_str = std::str::from_utf8(size_token)
            .map_err(|_| {
                PoolError::CasFailure(
                    "malformed chunked HTTP response: non-UTF-8 chunk size".to_string(),
                )
            })?
            .trim();
        let chunk_size = usize::from_str_radix(size_str, 16).map_err(|_| {
            PoolError::CasFailure(format!(
                "malformed chunked HTTP response: invalid chunk size `{size_str}`"
            ))
        })?;

        pos += line_end_rel + 1;

        if chunk_size == 0 {
            return Ok(out);
        }

        let end = pos.checked_add(chunk_size).ok_or_else(|| {
            PoolError::CasFailure("malformed chunked HTTP response: size overflow".to_string())
        })?;
        if end > data.len() {
            return Err(PoolError::CasFailure(
                "malformed chunked HTTP response: truncated chunk payload".to_string(),
            ));
        }
        out.extend_from_slice(&data[pos..end]);
        pos = end;

        if data[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if data[pos..].starts_with(b"\n") {
            pos += 1;
        } else {
            return Err(PoolError::CasFailure(
                "malformed chunked HTTP response: missing CRLF after chunk payload".to_string(),
            ));
        }
    }
}

fn escape_curl_config_value(value: &str) -> Result<String, PoolError> {
    validate_no_control_chars("curl config value", value)?;
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            other => escaped.push(other),
        }
    }
    Ok(escaped)
}

fn build_curl_config(url: &str, headers: &[(String, String)]) -> Result<String, PoolError> {
    let mut cfg = String::new();
    cfg.push_str(&format!("url = \"{}\"\n", escape_curl_config_value(url)?));
    cfg.push_str("header = \"Content-Type: application/json\"\n");
    cfg.push_str("header = \"Accept: application/json\"\n");
    for (name, value) in headers {
        validate_header(name, value)?;
        let line = format!("{name}: {value}");
        cfg.push_str(&format!(
            "header = \"{}\"\n",
            escape_curl_config_value(&line)?
        ));
    }
    Ok(cfg)
}

fn http_post_https_via_curl(
    url: &str,
    headers: &[(String, String)],
    payload: &[u8],
    timeout: Duration,
    secret: Option<&str>,
) -> Result<(u16, Vec<u8>), PoolError> {
    let curl_config = build_curl_config(url, headers)?;
    let payload_file = TempFileGuard::create("req", payload)?;
    let response_file = TempFileGuard::create("resp", &[])?;

    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let timeout_secs = timeout.as_secs().max(1);

    let mut cmd = Command::new(curl_bin);
    cmd.args([
        "--silent",
        "--show-error",
        "--config",
        "-",
        "--request",
        "POST",
        "--max-time",
    ])
    .arg(timeout_secs.to_string())
    .arg("--data-binary")
    .arg(format!("@{}", payload_file.path().display()))
    .arg("--output")
    .arg(response_file.path())
    .args(["--write-out", "%{http_code}"]);

    let supervisor_ms = timeout_secs
        .saturating_add(5)
        .saturating_mul(1000)
        .min(u32::MAX as u64) as u32;
    let policy = axiom_smt::TimeoutPolicy::from_millis(supervisor_ms);

    let output = axiom_smt::execute_supervised_command(cmd, Some(curl_config.as_bytes()), policy)
        .map_err(|err| {
        PoolError::CasFailure(format!(
            "HTTPS curl invocation failed: {}",
            sanitize_error_text(&err.to_string(), secret)
        ))
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let sanitized = sanitize_error_text(&stderr, secret);
        return Err(PoolError::CasFailure(format!(
            "HTTPS curl request failed (exit {:?}): {sanitized}",
            output.status.code()
        )));
    }

    let status_str = String::from_utf8_lossy(&output.stdout);
    let status_code = status_str.trim().parse::<u16>().map_err(|_| {
        PoolError::CasFailure(format!(
            "HTTPS curl returned invalid HTTP status code `{}`",
            sanitize_error_text(status_str.trim(), secret)
        ))
    })?;

    let mut body = Vec::new();
    let file = File::open(response_file.path()).map_err(|err| {
        PoolError::CasFailure(format!("failed to read HTTPS response file: {err}"))
    })?;
    file.take((MAX_RESPONSE_BYTES as u64) + 1)
        .read_to_end(&mut body)
        .map_err(|err| {
            PoolError::CasFailure(format!("failed to read HTTPS response bytes: {err}"))
        })?;

    if body.len() > MAX_RESPONSE_BYTES {
        return Err(PoolError::CasFailure(
            "LLM HTTPS response exceeded maximum allowed size".to_string(),
        ));
    }

    Ok((status_code, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_parse_canonical_and_aliases() {
        assert_eq!(LlmProvider::parse("openai"), Some(LlmProvider::OpenAi));
        assert_eq!(
            LlmProvider::parse("anthropic"),
            Some(LlmProvider::Anthropic)
        );
        assert_eq!(LlmProvider::parse("gemini"), Some(LlmProvider::Gemini));
        assert_eq!(LlmProvider::parse("ollama"), Some(LlmProvider::Ollama));
        assert_eq!(
            LlmProvider::parse("openai-compat"),
            Some(LlmProvider::OpenAiCompat)
        );
        assert_eq!(LlmProvider::parse("http"), Some(LlmProvider::OpenAiCompat));
        assert_eq!(
            LlmProvider::parse("custom"),
            Some(LlmProvider::OpenAiCompat)
        );
        assert_eq!(LlmProvider::parse("mock"), None);
        assert_eq!(LlmProvider::parse("codex"), None);
        assert_eq!(LlmProvider::parse("unknown"), None);
    }

    #[test]
    fn endpoint_url_normalization_handles_all_shapes() {
        assert_eq!(
            build_endpoint_url(
                LlmProvider::OpenAiCompat,
                Some("http://127.0.0.1:8080"),
                "m"
            )
            .unwrap(),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint_url(
                LlmProvider::OpenAiCompat,
                Some("http://127.0.0.1:8080/v1"),
                "m"
            )
            .unwrap(),
            "http://127.0.0.1:8080/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint_url(
                LlmProvider::OpenAiCompat,
                Some("http://127.0.0.1:8080/custom/v1/chat/completions"),
                "m"
            )
            .unwrap(),
            "http://127.0.0.1:8080/custom/v1/chat/completions"
        );
        assert_eq!(
            build_endpoint_url(
                LlmProvider::Gemini,
                Some("http://127.0.0.1:9000"),
                "gemini-2.5-flash"
            )
            .unwrap(),
            "http://127.0.0.1:9000/v1beta/models/gemini-2.5-flash:generateContent"
        );
        assert_eq!(
            build_endpoint_url(
                LlmProvider::Gemini,
                Some("http://127.0.0.1:9000/v1beta/models/custom:generateContent"),
                "gemini-2.5-flash"
            )
            .unwrap(),
            "http://127.0.0.1:9000/v1beta/models/custom:generateContent"
        );
        assert!(build_endpoint_url(LlmProvider::OpenAiCompat, None, "m").is_err());
    }

    #[test]
    fn curl_config_escapes_and_rejects_injection() {
        let cfg = build_curl_config(
            "https://example.com/v1/chat/completions",
            &[("Authorization".to_string(), "Bearer a\"b\\c".to_string())],
        )
        .unwrap();
        assert!(cfg.contains("url = \"https://example.com/v1/chat/completions\"\n"));
        assert!(cfg.contains("header = \"Authorization: Bearer a\\\"b\\\\c\"\n"));

        assert!(build_curl_config("https://example.com/v1\nheader = \"X-Evil: 1\"", &[]).is_err());
        assert!(build_curl_config(
            "https://example.com/v1",
            &[("X-Test".to_string(), "val\r\nX-Injected: yes".to_string())]
        )
        .is_err());
    }

    #[test]
    fn decode_chunked_body_valid_and_truncated() {
        let raw = b"5\r\nHello\r\n7;ext=1\r\n World!\r\n0\r\n\r\n";
        assert_eq!(decode_chunked_body(raw).unwrap(), b"Hello World!");
        assert!(decode_chunked_body(b"a\r\nshort").is_err());
    }

    #[test]
    fn parse_url_supports_ipv6() {
        let parsed = parse_url("http://[::1]:11434/v1/chat/completions").unwrap();
        assert!(!parsed.is_https);
        assert_eq!(parsed.host, "::1");
        assert_eq!(parsed.port, 11434);
        assert_eq!(parsed.host_header, "[::1]:11434");
        assert_eq!(parsed.target, "/v1/chat/completions");
    }

    #[test]
    fn sanitize_error_text_redacts_secret() {
        let msg = sanitize_error_text(
            "invalid key sk-super-secret-1234",
            Some("sk-super-secret-1234"),
        );
        assert!(!msg.contains("sk-super-secret-1234"));
        assert!(msg.contains("[REDACTED]"));
    }

    #[test]
    fn gemini_default_model_and_system_prompt_syntax_hints() {
        assert_eq!(LlmProvider::Gemini.default_model(), "gemini-3.5-flash-lite");
        assert!(SYSTEM_PROMPT.contains("if cond { a } else { b }"));
        assert!(SYSTEM_PROMPT.contains("NEVER write `if ... then ...`"));
        assert!(SYSTEM_PROMPT.contains("NO tuple matching `match (a, b)`"));
        assert!(SYSTEM_PROMPT.contains("do NOT destructure records in `match`"));
        assert!(SYSTEM_PROMPT.contains("Type { ...base, field: val }"));
        assert!(SYSTEM_PROMPT.contains("0.0d"));
        assert!(SYSTEM_PROMPT.contains("Option.Some(v)"));
        assert!(SYSTEM_PROMPT.contains("forall i in start..end"));
    }
}
