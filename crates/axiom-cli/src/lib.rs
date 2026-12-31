//! Command-line entry points for the Axiom toolchain.

mod bridge;
mod lsp;
mod sarif;

use std::error::Error;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use axiom_agent_pool::{AgentTaskPool, PoolError, PoolVerificationPolicy, SmtResult};
use axiom_db::certificate::{
    audit_certificate_with_policy, sha256_hex, CertAuditOptions, CertSolverInfo, CertifiedFile,
    CertifiedFunction, CertifiedImport, ProofCertificate,
};
use axiom_db::{
    compute_module_hash, current_verification_profile_hash, AstDatabase, DbError, NodeHash,
    CURRENT_VERIFICATION_PROFILE,
};
use axiom_diagnostics::{
    diagnose_module_with_config, DiagnosticReport, DiagnosticStatus, FalsificationStatus,
    ObligationOutcome,
};
use axiom_effects::check_module_effects;
use axiom_ffi_gen::{
    generate_c_abi_rust_glue, generate_c_header, generate_c_header_with_prefix,
    generate_standalone_c_abi_rust_adapter, generate_typescript_bindings_with_options, FfiError,
};
use axiom_hole_extractor::{extract_holes, extract_holes_with_sources, HoleTask};
use axiom_parser::{load_module_with_imports, parse_module, LoadError, ParseError};
use axiom_smt::{find_z3_executable, generate_smtlib2_with_module, resolve_solver_identity};
use axiom_transpiler::{transpile_typed, TranspileError};
use axiom_vfs::{export_database_module, export_module_to_source, format_source, VfsError};
use axiom_wit::{generate_wit, generate_wit_guest_rust_glue, WitError};
use bridge::generate_unity_bridge;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
    Sarif,
}

#[derive(Debug, Parser)]
#[command(name = "axiom", version, about = "The Axiom language toolchain")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Parse an Axiom source file and report its unresolved holes.
    Check { file: PathBuf },

    /// Verify contracts and effects with SMT solver and counter-example generator.
    Verify {
        /// One or more Axiom source files or directories (recursively discovers `.ax` files).
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,

        /// Output results as JSON for machine consumption / multi-agent self-healing.
        #[arg(long)]
        json: bool,

        /// Output format: `text`, `json`, or `sarif` (SARIF 2.1.0).
        #[arg(long, value_enum)]
        format: Option<OutputFormat>,

        /// Strict mode: require formal theorem proof (Proved) for all contracted functions (reject Sampled/Skipped).
        #[arg(long)]
        strict: bool,

        /// Run mutation-based contract falsification to detect overly weak ensures clauses.
        #[arg(long)]
        check_contract_strength: bool,

        /// Exit non-zero if any function has a weak contract detected by falsification.
        #[arg(long)]
        fail_on_weak: bool,

        /// Maximum number of deterministic AST mutants evaluated per function during falsification.
        #[arg(long)]
        max_mutants: Option<usize>,

        /// Emit a sealed ProofCertificate JSON file when verification succeeds (fail-closed).
        #[arg(long)]
        emit_cert: Option<PathBuf>,

        /// Fail closed unless the active Z3 solver binary SHA-256 matches this 64-hex digest.
        #[arg(long)]
        pin_solver_sha256: Option<String>,
    },

    /// Format Axiom source files while preserving comments and declaration order.
    ///
    /// Pass `--canonical-ast` to project directly from the parsed AST (stripping comments).
    Fmt {
        /// One or more Axiom source files or directories (recursively discovers `.ax` files).
        #[arg(required = true, num_args = 1..)]
        paths: Vec<PathBuf>,

        /// Check if files are formatted without modifying them.
        #[arg(long)]
        check: bool,

        /// Project directly from the parsed AST via `export_module_to_source` (strips comments).
        #[arg(long)]
        canonical_ast: bool,
    },

    /// Diagnose Axiom toolchain health (Z3 solver, Rust toolchain, verification profile).
    Doctor {
        /// Output diagnostics as structured JSON.
        #[arg(long)]
        json: bool,

        /// Fail closed unless the active Z3 solver binary SHA-256 matches this 64-hex digest.
        #[arg(long)]
        pin_solver_sha256: Option<String>,
    },

    /// Audit an offline ProofCertificate JSON artifact against source files and gate policy.
    AuditCert {
        /// Path to the ProofCertificate JSON file.
        cert: PathBuf,

        /// Optional base directory used to resolve relative paths inside the certificate.
        #[arg(long)]
        base_dir: Option<PathBuf>,

        /// Require every contracted function to be mutation-strong (Strong with >0 mutants killed).
        #[arg(long)]
        require_strong: bool,

        /// Require the certificate's recorded solver SHA-256 to match this 64-hex digest.
        #[arg(long)]
        pin_solver_sha256: Option<String>,

        /// Output audit report as structured JSON.
        #[arg(long)]
        json: bool,
    },

    /// Start the built-in Axiom Language Server Protocol (LSP) server over stdio.
    Lsp,

    /// Export Axiom functions and mathematical contracts to standard SMT-LIB2 (.smt2) format.
    ExportSmt2 {
        file: PathBuf,

        /// Write generated SMT-LIB2 query to a file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Extract implementation-hole tasks as JSON.
    ExtractHoles {
        file: PathBuf,

        /// Write one `<hole_id>.json` task file into this directory.
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },

    /// Transpile a hole-free Axiom source file to Rust.
    EmitRust {
        file: PathBuf,

        /// Write generated Rust to a file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Bypass formal verification gate (DANGEROUS: emits unverified code with warning).
        #[arg(long)]
        unsafe_unverified: bool,
    },

    /// Transpile, compile, and execute a hole-free Axiom program.
    Run {
        file: PathBuf,

        /// Bypass formal verification gate (DANGEROUS: runs unverified code with warning).
        #[arg(long)]
        unsafe_unverified: bool,
    },

    /// Generate a WebAssembly Component Model interface.
    ExportWit {
        file: PathBuf,

        /// Write generated WIT to a file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// WIT package ID. Defaults to the source file name in the `axiom` namespace.
        #[arg(long)]
        package: Option<String>,

        /// Emit `wit-bindgen` guest Rust glue instead of a `.wit` interface file.
        #[arg(long)]
        guest_rust: bool,

        /// Bypass formal verification gate (DANGEROUS: emits unverified bindings with warning).
        #[arg(long)]
        unsafe_unverified: bool,
    },

    /// Generate TypeScript declarations, C header files, or Rust C-ABI glue.
    ExportFfi {
        file: PathBuf,

        /// Target language: `ts`, `c`, `c-prefixed`, `rust`, or `rust-adapter`.
        #[arg(long)]
        lang: String,

        /// Write generated bindings to a file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Custom header guard name (for C headers).
        #[arg(long)]
        guard: Option<String>,

        /// Emit self-contained bindings (`rust-adapter` for `rust`, `axiom_`-prefixed header for `c`).
        #[arg(long)]
        self_contained: bool,

        /// Map `Int` and `Decimal` to `bigint` in generated TypeScript bindings.
        #[arg(long)]
        ts_bigint: bool,

        /// Bypass formal verification gate (DANGEROUS: emits unverified bindings with warning).
        #[arg(long)]
        unsafe_unverified: bool,
    },

    /// Scaffold a new Axiom project structure.
    Scaffold {
        /// Name of the new Axiom project.
        name: String,

        /// Project target template: `web`, `native`, or `ffi`.
        #[arg(long, default_value = "web")]
        target: String,

        /// Output directory where project files will be generated.
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },

    /// Generate an engine bridge from an Axiom source module.
    Bridge {
        source: PathBuf,

        /// Engine target. Currently supported: `unity`.
        #[arg(long)]
        target: String,

        /// Directory where generated bridge files will be written.
        #[arg(long)]
        out: PathBuf,

        /// Native library name used by generated P/Invoke declarations.
        #[arg(long, default_value = "axiom")]
        library_name: String,

        /// Bypass formal verification gate (DANGEROUS: emits unverified bridge with warning).
        #[arg(long)]
        unsafe_unverified: bool,
    },

    /// Store and retrieve content-addressed modules in the AST database.
    Db {
        #[command(subcommand)]
        command: DatabaseCommands,
    },

    /// Manage and coordinate multi-agent hole-filling tasks with SMT verification.
    Pool {
        #[command(subcommand)]
        action: PoolAction,
    },

    /// Display canonical identity, version, and cryptographic hash of the verification solver.
    SolverInfo {
        /// Output solver identity as structured JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum PoolAction {
    /// Inspect an expression file without submitting it or issuing a proof.
    InspectCandidate {
        file: PathBuf,
        #[arg(long)]
        hole: String,
        /// Path to the candidate text, never interpreted as an inline expression.
        #[arg(long)]
        expr: PathBuf,
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        json: bool,
    },

    /// Show current hole tasks, pending holes, and resolution status in an Axiom file.
    Status {
        file: PathBuf,

        /// Optional path to shared AST database file.
        #[arg(long)]
        db: Option<PathBuf>,

        /// Strict verification policy: require formal SMT proof for contracted functions.
        #[arg(long)]
        strict: bool,

        /// Output status and task envelopes as structured JSON.
        #[arg(long)]
        json: bool,
    },

    /// Submit a candidate expression solution for a specific hole and verify with SMT.
    Submit {
        file: PathBuf,

        /// Hole ID to resolve (e.g. `calc_gem_pickup_range_h0`).
        #[arg(long)]
        hole: String,

        /// Axiom expression string fulfilling the hole, or path to file containing expression.
        #[arg(long)]
        expr: String,

        /// Optional path to shared AST database file.
        #[arg(long)]
        db: Option<PathBuf>,

        /// Strict verification policy: require formal SMT proof.
        #[arg(long)]
        strict: bool,

        /// Output submission result and CAS events as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Assemble verified module from solutions into a target Axiom file or stdout.
    Assemble {
        file: PathBuf,

        /// Optional solutions JSON mapping hole_id -> expression string.
        #[arg(long)]
        solutions: Option<PathBuf>,

        /// Optional path to shared AST database file.
        #[arg(long)]
        db: Option<PathBuf>,

        /// Write assembled module to a file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Strict verification policy: require formal SMT proof.
        #[arg(long)]
        strict: bool,
    },

    /// Automatically solve and self-heal a hole using an LLM or agent engine.
    Solve {
        file: PathBuf,

        /// Hole ID to resolve (e.g. `abs_impl`).
        #[arg(long)]
        hole: String,

        /// Agent engine to use: `mock`, `codex`, `openai`, `anthropic`, `gemini`, `ollama`, or `openai-compat`. Defaults to `mock`.
        #[arg(long, default_value = "mock")]
        engine: String,

        /// Optional model override (defaults per provider or `AXIOM_LLM_MODEL`).
        #[arg(long)]
        model: Option<String>,

        /// Optional HTTP/HTTPS base URL override (required for `openai-compat`, or set `AXIOM_LLM_BASE_URL`).
        #[arg(long)]
        base_url: Option<String>,

        /// Optional environment variable name containing the provider API key.
        #[arg(long)]
        api_key_env: Option<String>,

        /// Optional sampling temperature forwarded to the LLM provider.
        #[arg(long)]
        temperature: Option<f32>,

        /// Per-request HTTP timeout in seconds.
        #[arg(long, default_value_t = 60)]
        timeout_secs: u64,

        /// Maximum self-healing iterations.
        #[arg(long, default_value_t = 3)]
        max_steps: usize,
        /// Render repair feedback as full or compact. The first prompt is unchanged.
        #[arg(long, default_value = "full")]
        feedback_mode: axiom_agent_pool::auto_heal::FeedbackMode,
        /// Keep the regular diagnostic even after a repeated syntax failure.
        #[arg(long)]
        no_repeat_hints: bool,

        /// Optional path to shared AST database file.
        #[arg(long)]
        db: Option<PathBuf>,

        /// Strict verification policy: require formal SMT proof.
        #[arg(long)]
        strict: bool,

        /// Patch the verified solution back into the `.ax` source file (comment-preserving).
        #[arg(long)]
        apply: bool,

        /// Output auto-heal execution history as structured JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DatabaseCommands {
    /// Parse an Axiom file and store its AST by content hash.
    Put {
        file: PathBuf,

        /// Path to the persistent AST database.
        #[arg(long, default_value = ".axiom/astdb.json")]
        db: PathBuf,
    },

    /// Export a stored module as deterministic Axiom source.
    Export {
        hash: NodeHash,

        /// Path to the persistent AST database.
        #[arg(long, default_value = ".axiom/astdb.json")]
        db: PathBuf,

        /// Write source to a file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Debug)]
pub enum CliError {
    ReadSource {
        path: PathBuf,
        source: io::Error,
    },
    Parse {
        path: PathBuf,
        source: ParseError,
    },
    Load {
        path: PathBuf,
        source: LoadError,
    },
    EffectViolation(String),
    TypeError(String),
    Serialize(serde_json::Error),
    CreateDirectory {
        path: PathBuf,
        source: io::Error,
    },
    WriteFile {
        path: PathBuf,
        source: io::Error,
    },
    Transpile {
        path: PathBuf,
        source: TranspileError,
    },
    RustCompiler(io::Error),
    RustCompilationFailed(Option<i32>),
    Execute {
        path: PathBuf,
        source: io::Error,
    },
    ProgramFailed(Option<i32>),
    VerificationFailed,
    OpenDatabase {
        path: PathBuf,
        source: DbError,
    },
    DatabaseProjection(VfsError),
    Wit(WitError),
    Ffi(FfiError),
    InvalidFfiLanguage(String),
    InvalidBridgeTarget(String),
    Pool(PoolError),
    HoleVerificationRejected(String),
    UnverifiedContracts {
        message: String,
    },
    InvalidArgument(String),
    SolverPinFailed(String),
    Certificate(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadSource { path, source } => {
                write!(formatter, "could not read `{}`: {source}", path.display())
            }
            Self::Parse { path, source } => {
                write!(formatter, "could not parse `{}`: {source}", path.display())
            }
            Self::Load { path, source } => {
                write!(formatter, "could not load `{}`: {source}", path.display())
            }
            Self::EffectViolation(message) => {
                write!(formatter, "effect check failed: {message}")
            }
            Self::TypeError(message) => {
                write!(formatter, "type check failed: {message}")
            }
            Self::Serialize(source) => {
                write!(formatter, "could not serialize: {source}")
            }
            Self::CreateDirectory { path, source } => write!(
                formatter,
                "could not create output directory `{}`: {source}",
                path.display()
            ),
            Self::WriteFile { path, source } => {
                write!(formatter, "could not write `{}`: {source}", path.display())
            }
            Self::Transpile { path, source } => {
                write!(
                    formatter,
                    "could not transpile `{}`: {source}",
                    path.display()
                )
            }
            Self::RustCompiler(source) => write!(formatter, "could not start rustc: {source}"),
            Self::RustCompilationFailed(code) => {
                write!(formatter, "rustc failed with {}", format_exit_code(*code))
            }
            Self::Execute { path, source } => {
                write!(
                    formatter,
                    "could not execute `{}`: {source}",
                    path.display()
                )
            }
            Self::ProgramFailed(code) => {
                write!(formatter, "program failed with {}", format_exit_code(*code))
            }
            Self::VerificationFailed => write!(formatter, "verification failed with diagnostics"),
            Self::OpenDatabase { path, source } => {
                write!(
                    formatter,
                    "could not open AST database `{}`: {source}",
                    path.display()
                )
            }
            Self::DatabaseProjection(source) => write!(formatter, "{source}"),
            Self::Wit(source) => write!(formatter, "could not generate WIT: {source}"),
            Self::Ffi(source) => write!(formatter, "could not generate FFI bindings: {source}"),
            Self::InvalidFfiLanguage(lang) => {
                write!(
                    formatter,
                    "unsupported FFI target language `{lang}` (supported: ts, c, c-prefixed, rust, rust-adapter)"
                )
            }
            Self::InvalidBridgeTarget(target) => {
                write!(
                    formatter,
                    "unsupported bridge target `{target}` (supported: unity)"
                )
            }
            Self::Pool(source) => write!(formatter, "{source}"),
            Self::HoleVerificationRejected(reason) => {
                write!(formatter, "hole verification rejected: {reason}")
            }
            Self::UnverifiedContracts { message } => {
                write!(formatter, "formal verification gate failed: {message}")
            }
            Self::InvalidArgument(message) => {
                write!(formatter, "invalid argument: {message}")
            }
            Self::SolverPinFailed(message) => {
                write!(formatter, "solver pin check failed: {message}")
            }
            Self::Certificate(message) => {
                write!(formatter, "certificate error: {message}")
            }
        }
    }
}

impl Error for CliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::ReadSource { source, .. }
            | Self::CreateDirectory { source, .. }
            | Self::WriteFile { source, .. }
            | Self::RustCompiler(source)
            | Self::Execute { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::Load { source, .. } => Some(source),
            Self::EffectViolation(_) | Self::TypeError(_) => None,
            Self::Serialize(source) => Some(source),
            Self::Transpile { source, .. } => Some(source),
            Self::OpenDatabase { source, .. } => Some(source),
            Self::DatabaseProjection(source) => Some(source),
            Self::Wit(source) => Some(source),
            Self::Ffi(source) => Some(source),
            Self::Pool(source) => Some(source),
            Self::InvalidFfiLanguage(_)
            | Self::InvalidBridgeTarget(_)
            | Self::RustCompilationFailed(_)
            | Self::ProgramFailed(_)
            | Self::VerificationFailed
            | Self::HoleVerificationRejected(_)
            | Self::UnverifiedContracts { .. }
            | Self::InvalidArgument(_)
            | Self::SolverPinFailed(_)
            | Self::Certificate(_) => None,
        }
    }
}

pub fn run(cli: Cli) -> Result<(), CliError> {
    match cli.command {
        Commands::Check { file } => check(&file),
        Commands::Verify {
            paths,
            json,
            format,
            strict,
            check_contract_strength,
            fail_on_weak,
            max_mutants,
            emit_cert,
            pin_solver_sha256,
        } => {
            let output_format = match (json, format) {
                (true, None | Some(OutputFormat::Json)) => OutputFormat::Json,
                (true, Some(other)) => {
                    return Err(CliError::InvalidArgument(format!(
                        "cannot combine `--json` with `--format {}`",
                        match other {
                            OutputFormat::Text => "text",
                            OutputFormat::Json => "json",
                            OutputFormat::Sarif => "sarif",
                        }
                    )));
                }
                (false, Some(fmt)) => fmt,
                (false, None) => OutputFormat::Text,
            };
            verify(
                &paths,
                output_format,
                strict,
                check_contract_strength,
                fail_on_weak,
                max_mutants,
                emit_cert.as_deref(),
                pin_solver_sha256.as_deref(),
            )
        }
        Commands::Fmt {
            paths,
            check,
            canonical_ast,
        } => fmt_sources(&paths, check, canonical_ast),
        Commands::Doctor {
            json,
            pin_solver_sha256,
        } => doctor(json, pin_solver_sha256.as_deref()),
        Commands::AuditCert {
            cert,
            base_dir,
            require_strong,
            pin_solver_sha256,
            json,
        } => audit_cert(
            &cert,
            base_dir.as_deref(),
            require_strong,
            pin_solver_sha256.as_deref(),
            json,
        ),
        Commands::Lsp => match lsp::run_lsp_stdio() {
            Ok(true) => Ok(()),
            Ok(false) => Err(CliError::VerificationFailed),
            Err(err) => Err(CliError::Certificate(format!("LSP I/O error: {err}"))),
        },
        Commands::ExportSmt2 { file, output } => export_smt2(&file, output.as_deref()),
        Commands::ExtractHoles { file, out_dir } => extract(&file, out_dir.as_deref()),
        Commands::EmitRust {
            file,
            output,
            unsafe_unverified,
        } => emit_rust(&file, output.as_deref(), unsafe_unverified),
        Commands::Run {
            file,
            unsafe_unverified,
        } => compile_and_run(&file, unsafe_unverified),
        Commands::ExportWit {
            file,
            output,
            package,
            guest_rust,
            unsafe_unverified,
        } => export_wit(
            &file,
            output.as_deref(),
            package.as_deref(),
            guest_rust,
            unsafe_unverified,
        ),
        Commands::ExportFfi {
            file,
            lang,
            output,
            guard,
            self_contained,
            ts_bigint,
            unsafe_unverified,
        } => export_ffi(
            &file,
            &lang,
            output.as_deref(),
            guard.as_deref(),
            self_contained,
            ts_bigint,
            unsafe_unverified,
        ),
        Commands::Scaffold {
            name,
            target,
            out_dir,
        } => scaffold(&name, &target, out_dir.as_deref()),
        Commands::Bridge {
            source,
            target,
            out,
            library_name,
            unsafe_unverified,
        } => generate_bridge(&source, &target, &out, &library_name, unsafe_unverified),
        Commands::Db { command } => match command {
            DatabaseCommands::Put { file, db } => database_put(&file, &db),
            DatabaseCommands::Export { hash, db, out } => {
                database_export(&hash, &db, out.as_deref())
            }
        },
        Commands::Pool { action } => handle_pool_action(action),
        Commands::SolverInfo { json } => solver_info(json),
    }
}

fn solver_info(json: bool) -> Result<(), CliError> {
    let identity = resolve_solver_identity();
    if json {
        let serialized = serde_json::to_string_pretty(&identity).map_err(CliError::Serialize)?;
        println!("{serialized}");
    } else {
        println!("Backend:   {}", identity.backend);
        println!("Available: {}", identity.available);
        println!("Version:   {}", identity.version);
        if let Some(path) = &identity.path {
            println!("Path:      {}", path);
        }
        if let Some(sha256) = &identity.sha256 {
            println!("SHA-256:   {}", sha256);
        }
    }
    Ok(())
}

fn probe_tool_version(program: &str) -> Option<String> {
    let output = Command::new(program).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().next()?.trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_owned())
    }
}

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn check_solver_pin(solver: &axiom_smt::SolverIdentity, pin: &str) -> Result<(), String> {
    if !is_valid_sha256_hex(pin) {
        return Err(format!(
            "invalid --pin-solver-sha256 `{pin}`: expected 64 hexadecimal characters"
        ));
    }
    if !solver.available {
        return Err(format!(
            "Z3 solver is missing; cannot satisfy --pin-solver-sha256 `{pin}`"
        ));
    }
    match solver.sha256.as_deref() {
        Some(sha) if sha.eq_ignore_ascii_case(pin) => Ok(()),
        Some(sha) => Err(format!(
            "active Z3 solver SHA-256 `{sha}` does not match pinned `{pin}`"
        )),
        None => Err(format!(
            "active Z3 solver SHA-256 could not be computed; cannot satisfy --pin-solver-sha256 `{pin}`"
        )),
    }
}

fn doctor(json: bool, pin_solver_sha256: Option<&str>) -> Result<(), CliError> {
    let solver = resolve_solver_identity();
    let rustc_version = probe_tool_version("rustc");
    let cargo_version = probe_tool_version("cargo");
    let axiom_version = env!("CARGO_PKG_VERSION");
    let pin_error = pin_solver_sha256.and_then(|pin| check_solver_pin(&solver, pin).err());
    let healthy = solver.available && pin_error.is_none();

    if json {
        let mut report = serde_json::json!({
            "healthy": healthy,
            "axiom_version": axiom_version,
            "verification_profile": CURRENT_VERIFICATION_PROFILE,
            "solver": solver,
            "rustc": {
                "available": rustc_version.is_some(),
                "version": rustc_version,
            },
            "cargo": {
                "available": cargo_version.is_some(),
                "version": cargo_version,
            },
        });
        if let Some(pin) = pin_solver_sha256 {
            report["solver_pin"] = serde_json::json!({
                "expected": pin,
                "matched": pin_error.is_none(),
                "error": pin_error,
            });
        }
        let serialized = serde_json::to_string_pretty(&report).map_err(CliError::Serialize)?;
        println!("{serialized}");
    } else {
        println!("Axiom Toolchain Doctor");
        println!("  [OK]      axiom                v{axiom_version}");
        println!("  [OK]      verification profile {CURRENT_VERIFICATION_PROFILE}");
        if solver.available {
            println!("  [OK]      Z3 solver            {}", solver.version);
            if let Some(path) = &solver.path {
                println!("            path:                {path}");
            }
            if let Some(sha256) = &solver.sha256 {
                println!("            sha256:              {sha256}");
            }
        } else {
            println!("  [MISSING] Z3 solver            not found");
            println!(
                "            hint: Install Z3 (e.g. `winget install Microsoft.Z3`, `brew install z3`, or `apt install z3`) or set AXIOM_Z3_PATH."
            );
        }
        if let Some(pin) = pin_solver_sha256 {
            match &pin_error {
                None => println!("  [OK]      solver pin           {pin}"),
                Some(err) => println!("  [FAIL]    solver pin           {err}"),
            }
        }
        match &rustc_version {
            Some(version) => println!("  [OK]      rustc                {version}"),
            None => {
                println!("  [MISSING] rustc                not found");
                println!(
                    "            hint: Install Rust via https://rustup.rs (required for `axiom run`)."
                );
            }
        }
        match &cargo_version {
            Some(version) => println!("  [OK]      cargo                {version}"),
            None => {
                println!("  [MISSING] cargo                not found");
                println!("            hint: Install Rust/Cargo via https://rustup.rs.");
            }
        }
        println!(
            "Status: {}",
            if healthy {
                "healthy".to_owned()
            } else if let Some(err) = &pin_error {
                format!("unhealthy ({err})")
            } else {
                "unhealthy (required Z3 solver is missing)".to_owned()
            }
        );
    }

    if healthy {
        Ok(())
    } else if let Some(err) = pin_error {
        Err(CliError::SolverPinFailed(err))
    } else {
        Err(CliError::VerificationFailed)
    }
}

fn audit_cert(
    cert_path: &Path,
    base_dir: Option<&Path>,
    require_strong: bool,
    pin_solver_sha256: Option<&str>,
    json: bool,
) -> Result<(), CliError> {
    let raw = fs::read_to_string(cert_path).map_err(|source| CliError::ReadSource {
        path: cert_path.to_owned(),
        source,
    })?;
    let cert: ProofCertificate = serde_json::from_str(&raw).map_err(|err| {
        CliError::Certificate(format!(
            "failed to parse certificate `{}`: {err}",
            cert_path.display()
        ))
    })?;

    let opts = CertAuditOptions {
        base_dir: base_dir.map(Path::to_path_buf),
        require_strong,
        pinned_solver_sha256: pin_solver_sha256.map(str::to_owned),
    };

    let report =
        audit_certificate_with_policy(&cert, &opts, axiom_diagnostics::evaluate_cert_audit_gate);

    if json {
        let serialized = serde_json::to_string_pretty(&report).map_err(CliError::Serialize)?;
        println!("{serialized}");
    } else {
        println!("Axiom Certificate Audit: {}", cert_path.display());
        println!(
            "  Status:          {}",
            if report.passed { "PASS" } else { "FAIL" }
        );
        println!("  integrity_ok:    {}", report.facts.integrity_ok);
        println!("  profile_matches: {}", report.facts.profile_matches);
        println!("  solver_hash_ok:  {}", report.facts.solver_hash_ok);
        println!("  files_match:     {}", report.facts.files_match);
        println!("  all_proved:      {}", report.facts.all_proved);
        println!("  all_strong:      {}", report.facts.all_strong);
        if !report.failures.is_empty() {
            println!("  Failures:");
            for failure in &report.failures {
                println!("    - {failure}");
            }
        }
    }

    if report.passed {
        Ok(())
    } else {
        Err(CliError::VerificationFailed)
    }
}

fn discover_ax_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, CliError> {
    let mut discovered = Vec::new();
    for path in paths {
        if !path.exists() {
            return Err(CliError::ReadSource {
                path: path.to_owned(),
                source: io::Error::new(io::ErrorKind::NotFound, "path does not exist"),
            });
        }
        if path.is_file() {
            discovered.push(path.to_owned());
        } else if path.is_dir() {
            collect_ax_files_recursive(path, &mut discovered)?;
        }
    }
    discovered.sort();
    discovered.dedup();
    Ok(discovered)
}

fn collect_ax_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), CliError> {
    let entries = fs::read_dir(dir).map_err(|source| CliError::ReadSource {
        path: dir.to_owned(),
        source,
    })?;
    let mut entry_paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| CliError::ReadSource {
            path: dir.to_owned(),
            source,
        })?;
        entry_paths.push(entry.path());
    }
    entry_paths.sort();

    for path in entry_paths {
        if path.is_dir() {
            let skip = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name == ".git" || name == "target");
            if !skip {
                collect_ax_files_recursive(&path, out)?;
            }
        } else if path.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("ax") {
            out.push(path);
        }
    }
    Ok(())
}

fn format_parse_error_snippet(path: &Path, source: &str, err: &ParseError) -> String {
    let lines: Vec<&str> = source.lines().collect();
    let line_idx = err.line.saturating_sub(1);
    let gutter_width = err.line.to_string().len().max(1);
    let mut out = format!("  --> {}:{}:{}\n", path.display(), err.line, err.column);
    let line_text = lines
        .get(line_idx)
        .copied()
        .or_else(|| (line_idx == lines.len()).then_some(""));
    if let Some(line_text) = line_text {
        let pad = " ".repeat(gutter_width);
        let col_offset = err.column.saturating_sub(1).min(line_text.chars().count());
        let caret_pad = " ".repeat(col_offset);
        out.push_str(&format!("  {pad} |\n"));
        out.push_str(&format!("  {} | {}\n", err.line, line_text));
        out.push_str(&format!("  {pad} | {caret_pad}^ {}", err.message));
    } else {
        out.push_str(&format!("  {}", err.message));
    }
    out
}

fn write_file_atomic(path: &Path, contents: &str) -> Result<(), CliError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp_path = parent.join(format!(".axiom-fmt-{}-{nonce}.tmp", std::process::id()));
    if let Err(source) = fs::write(&temp_path, contents) {
        let _ = fs::remove_file(&temp_path);
        return Err(CliError::WriteFile {
            path: temp_path,
            source,
        });
    }
    if let Err(source) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(CliError::WriteFile {
            path: path.to_owned(),
            source,
        });
    }
    Ok(())
}

/// Formats Axiom source files using comment-preserving formatting by default,
/// or canonical AST projection when `canonical_ast` is enabled.
fn fmt_sources(paths: &[PathBuf], check: bool, canonical_ast: bool) -> Result<(), CliError> {
    let files = discover_ax_files(paths)?;
    let mut unformatted = Vec::new();
    let mut parse_errors = 0usize;
    let mut formatted_count = 0usize;

    for file in &files {
        let source = read_source(file)?;
        let formatted = if canonical_ast {
            let parsed = match axiom_parser::parse_file_with_imports(&source) {
                Ok(parsed) => parsed,
                Err(err) => {
                    eprintln!(
                        "error: could not parse `{}`:\n{}",
                        file.display(),
                        format_parse_error_snippet(file, &source, &err)
                    );
                    parse_errors += 1;
                    continue;
                }
            };
            let body = export_module_to_source(&parsed.module);
            let mut canonical = String::new();
            for imp in &parsed.imports {
                canonical.push_str(&imp.format_source());
                canonical.push('\n');
            }
            if !parsed.imports.is_empty() && !body.is_empty() {
                canonical.push('\n');
            }
            canonical.push_str(&body);
            if !canonical.is_empty() && !canonical.ends_with('\n') {
                canonical.push('\n');
            }
            canonical
        } else {
            match format_source(&source) {
                Ok(formatted) => formatted,
                Err(err) => {
                    eprintln!(
                        "error: could not parse `{}`:\n{}",
                        file.display(),
                        format_parse_error_snippet(file, &source, &err)
                    );
                    parse_errors += 1;
                    continue;
                }
            }
        };

        if source.replace("\r\n", "\n") != formatted {
            if check {
                eprintln!("would reformat `{}`", file.display());
                unformatted.push(file.clone());
            } else {
                write_file_atomic(file, &formatted)?;
                formatted_count += 1;
            }
        }
    }

    if parse_errors > 0 || (check && !unformatted.is_empty()) {
        return Err(CliError::VerificationFailed);
    }

    if check {
        if canonical_ast {
            println!("All {} file(s) are canonically formatted.", files.len());
        } else {
            println!("All {} file(s) are formatted.", files.len());
        }
    } else if canonical_ast {
        println!(
            "Formatted {formatted_count} of {} file(s) (canonical AST format; comments are not preserved).",
            files.len()
        );
    } else {
        println!(
            "Formatted {formatted_count} of {} file(s) (comment-preserving format).",
            files.len()
        );
    }
    Ok(())
}

fn generate_bridge(
    source_path: &Path,
    target: &str,
    out: &Path,
    library_name: &str,
    unsafe_unverified: bool,
) -> Result<(), CliError> {
    if !target.eq_ignore_ascii_case("unity") {
        return Err(CliError::InvalidBridgeTarget(target.to_owned()));
    }

    let (module, _) = load_module_for_cli(source_path)?;
    enforce_code_emission_gate(&module, unsafe_unverified)?;
    let files = generate_unity_bridge(&module, library_name);

    fs::create_dir_all(out).map_err(|source| CliError::CreateDirectory {
        path: out.to_owned(),
        source,
    })?;
    for (filename, contents) in [
        ("AxiomNative.cs", files.native),
        ("AxiomDoubleBuffer.cs", files.double_buffer),
        ("AxiomAssetRegistry.cs", files.asset_registry),
        ("AxiomRunner.cs", files.runner),
        ("axiom_unity_ffi.rs", files.rust_adapter),
    ] {
        let path = out.join(filename);
        fs::write(&path, contents).map_err(|source| CliError::WriteFile { path, source })?;
    }

    println!("generated Unity bridge in {}", out.display());
    Ok(())
}

fn export_wit(
    file: &Path,
    output: Option<&Path>,
    package: Option<&str>,
    guest_rust: bool,
    unsafe_unverified: bool,
) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;
    enforce_code_emission_gate(&module, unsafe_unverified)?;
    let default_package = file
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("component");
    let pkg = package.unwrap_or(default_package);
    let wit = if guest_rust {
        generate_wit_guest_rust_glue(&module, pkg).map_err(CliError::Wit)?
    } else {
        generate_wit(&module, pkg).map_err(CliError::Wit)?
    };

    if let Some(output) = output {
        fs::write(output, wit).map_err(|source| CliError::WriteFile {
            path: output.to_owned(),
            source,
        })?;
    } else {
        io::stdout()
            .write_all(wit.as_bytes())
            .map_err(|source| CliError::WriteFile {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
    }
    Ok(())
}

fn export_ffi(
    file: &Path,
    lang: &str,
    output: Option<&Path>,
    guard: Option<&str>,
    self_contained: bool,
    ts_bigint: bool,
    unsafe_unverified: bool,
) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;
    let normalized_lang = lang.to_ascii_lowercase();
    if !matches!(
        normalized_lang.as_str(),
        "ts" | "typescript" | "c" | "header" | "c-prefixed" | "rust" | "c-abi" | "rust-adapter"
    ) {
        return Err(CliError::InvalidFfiLanguage(normalized_lang));
    }
    enforce_code_emission_gate(&module, unsafe_unverified)?;
    let default_guard = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("AXIOM_BINDINGS")
        .to_ascii_uppercase()
        + "_H";
    let guard_name = guard.unwrap_or(&default_guard);

    let code = match normalized_lang.as_str() {
        "ts" | "typescript" => {
            generate_typescript_bindings_with_options(&module, ts_bigint).map_err(CliError::Ffi)?
        }
        "c" | "header" => {
            if self_contained {
                generate_c_header_with_prefix(&module, guard_name, "axiom_")
                    .map_err(CliError::Ffi)?
            } else {
                generate_c_header(&module, guard_name).map_err(CliError::Ffi)?
            }
        }
        "c-prefixed" => {
            generate_c_header_with_prefix(&module, guard_name, "axiom_").map_err(CliError::Ffi)?
        }
        "rust" | "c-abi" => {
            if self_contained {
                generate_standalone_c_abi_rust_adapter(&module).map_err(CliError::Ffi)?
            } else {
                generate_c_abi_rust_glue(&module).map_err(CliError::Ffi)?
            }
        }
        "rust-adapter" => generate_standalone_c_abi_rust_adapter(&module).map_err(CliError::Ffi)?,
        _ => unreachable!(),
    };

    if let Some(output) = output {
        fs::write(output, code).map_err(|source| CliError::WriteFile {
            path: output.to_owned(),
            source,
        })?;
    } else {
        io::stdout()
            .write_all(code.as_bytes())
            .map_err(|source| CliError::WriteFile {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
    }
    Ok(())
}

fn scaffold(name: &str, target: &str, out_dir: Option<&Path>) -> Result<(), CliError> {
    let project_dir = match out_dir {
        Some(dir) => dir.join(name),
        None => PathBuf::from(name),
    };
    let src_dir = project_dir.join("src");

    fs::create_dir_all(&src_dir).map_err(|source| CliError::CreateDirectory {
        path: src_dir.clone(),
        source,
    })?;

    let main_ax = format!(
        r#"// {name} - Axiom Core Logic
type State = {{
    count: Int,
}} invariant {{
    count >= 0,
    count <= 1000000,
}}

fn init() -> State
    ensures {{ result.count == 0 }}
{{
    State {{ count: 0 }}
}}

fn calculate_next_count(current: Int) -> Int
    requires {{ current >= 0, current < 1000000 }}
    ensures {{ result == current + 1 }}
{{
    current + 1
}}

fn increment(s: State) -> State
    requires {{ s.count < 1000000 }}
    ensures {{ result.count == s.count + 1 }}
{{
    State {{ count: calculate_next_count(s.count) }}
}}
"#
    );

    let version = env!("CARGO_PKG_VERSION");
    let config = format!(
        r#"{{
  "name": "{name}",
  "version": "{version}",
  "target": "{target}",
  "main": "src/main.ax"
}}
"#
    );

    fs::write(src_dir.join("main.ax"), main_ax).map_err(|source| CliError::WriteFile {
        path: src_dir.join("main.ax"),
        source,
    })?;

    fs::write(project_dir.join("axiom.json"), config).map_err(|source| CliError::WriteFile {
        path: project_dir.join("axiom.json"),
        source,
    })?;

    println!(
        "Scaffolded new Axiom project `{name}` ({target}) in {}",
        project_dir.display()
    );
    Ok(())
}

fn database_put(file: &Path, database_path: &Path) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;
    let mut database = open_database(database_path)?;
    let record = database
        .insert_module(&module)
        .map_err(|err| CliError::DatabaseProjection(VfsError::Database(err)))?;
    println!("{}", record.module_hash);
    Ok(())
}

fn database_export(
    module_hash: &NodeHash,
    database_path: &Path,
    output: Option<&Path>,
) -> Result<(), CliError> {
    let database = open_database(database_path)?;
    let source =
        export_database_module(&database, module_hash).map_err(CliError::DatabaseProjection)?;

    if let Some(output) = output {
        fs::write(output, source).map_err(|source| CliError::WriteFile {
            path: output.to_owned(),
            source,
        })?;
    } else {
        io::stdout()
            .write_all(source.as_bytes())
            .map_err(|source| CliError::WriteFile {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
    }
    Ok(())
}

fn open_database(path: &Path) -> Result<AstDatabase, CliError> {
    AstDatabase::open(path).map_err(|source| CliError::OpenDatabase {
        path: path.to_owned(),
        source,
    })
}

fn check(file: &Path) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;

    if let Err(err) = check_module_effects(&module) {
        eprintln!("error in `{}`: {}", file.display(), err);
        eprintln!(
            "  hint: Declare required effects in `with [...]` or remove disallowed external calls."
        );
        return Err(CliError::VerificationFailed);
    }

    if let Err(err) = axiom_diagnostics::typecheck::check_module_types_skip_holes(&module) {
        eprintln!(
            "error in `{}` (in `{}`): {}",
            file.display(),
            err.function_name,
            err.message
        );
        eprintln!(
            "  hint: Ensure declarations, invariants, and expressions match their declared types."
        );
        return Err(CliError::VerificationFailed);
    }

    let hole_count = extract_holes(&module).len();

    println!(
        "OK {}: {} type(s), {} effect(s), {} function(s), {} unresolved hole(s)",
        file.display(),
        module.types.len(),
        module.effects.len(),
        module.functions.len(),
        hole_count
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn verify(
    paths: &[PathBuf],
    format: OutputFormat,
    strict: bool,
    check_contract_strength: bool,
    fail_on_weak: bool,
    max_mutants: Option<usize>,
    emit_cert: Option<&Path>,
    pin_solver_sha256: Option<&str>,
) -> Result<(), CliError> {
    let solver_identity = resolve_solver_identity();
    if let Some(pin) = pin_solver_sha256 {
        if let Err(err) = check_solver_pin(&solver_identity, pin) {
            return Err(CliError::SolverPinFailed(err));
        }
    }

    let files = discover_ax_files(paths)?;
    let single_file_mode = paths.len() == 1 && paths[0].is_file();
    let run_falsification = check_contract_strength || fail_on_weak;
    let effective_max_mutants = if emit_cert.is_some() && run_falsification && max_mutants.is_none()
    {
        Some(usize::MAX)
    } else {
        max_mutants
    };
    let canonical_cwd = std::env::current_dir()
        .ok()
        .and_then(|dir| fs::canonicalize(dir).ok());

    let mut all_ok = true;
    let mut skipped_functions = Vec::new();
    let mut proved_count = 0usize;
    let mut violation_count = 0usize;
    let mut weak_count = 0usize;
    let mut error_count = 0usize;
    let mut json_entries = Vec::new();
    let mut sarif_entries = Vec::new();
    let mut certified_files = Vec::new();

    let solver_name = if solver_identity.available || find_z3_executable().is_some() {
        "Microsoft Z3 SMT-LIB2 Engine"
    } else {
        "Axiom Symbolic Interval Engine (Discrete Grid Sampling)"
    };

    for file in &files {
        let raw_bytes = fs::read(file).map_err(|source| CliError::ReadSource {
            path: file.to_owned(),
            source,
        })?;
        let source = String::from_utf8(raw_bytes.clone()).map_err(|err| CliError::ReadSource {
            path: file.to_owned(),
            source: io::Error::new(io::ErrorKind::InvalidData, err),
        })?;
        let mut loaded_module_info: Option<(axiom_ast::Module, Vec<PathBuf>)> = None;
        let reports = match load_module_with_imports(file) {
            Ok((module, loaded_paths)) => {
                let diag =
                    diagnose_module_with_config(&module, run_falsification, effective_max_mutants);
                loaded_module_info = Some((module, loaded_paths));
                diag
            }
            Err(err) => {
                let suggested_action = match &err {
                    LoadError::Parse { error, .. } => format!(
                        "Correct the Axiom syntax near line {}, column {} and run diagnostics again.",
                        error.line, error.column
                    ),
                    LoadError::CircularImport { .. } => {
                        "Break the circular `import` cycle between the reported files.".into()
                    }
                    LoadError::PathTraversal { .. } => {
                        "Keep all `import` paths relative and inside the project directory.".into()
                    }
                    LoadError::Io { .. } => {
                        "Ensure every imported `.ax` file exists and is readable.".into()
                    }
                };
                vec![DiagnosticReport {
                    status: DiagnosticStatus::ParseError,
                    diagnosis: err.to_string(),
                    suggested_action,
                    ..Default::default()
                }]
            }
        };

        // Fail-Closed verification evaluation:
        // 1. Any ParseError, TypeError, EffectViolation, UnresolvedHole, ContractViolation, Unknown -> HARD FAIL.
        // 2. If function has contracts:
        //    - Proved -> PASS
        //    - Sampled -> PASS in default mode (with notice), FAIL in --strict mode
        //    - Skipped -> HARD FAIL (contract declared but skipped = unverified false positive risk!)
        // 3. If function has NO contracts:
        //    - Skipped -> PASS (no contracts to prove)
        // 4. With --fail-on-weak, any WeakContract falsification status -> HARD FAIL.
        for r in &reports {
            let is_weak = r
                .falsification
                .as_ref()
                .is_some_and(|f| f.status == FalsificationStatus::WeakContract);
            let gate_ok =
                axiom_diagnostics::evaluate_verify_gate(strict, r.status, r.has_contracts);
            if !gate_ok || (fail_on_weak && is_weak) {
                all_ok = false;
            }
            if r.status == DiagnosticStatus::Skipped && matches!(format, OutputFormat::Text) {
                let name = r.function_name.as_deref().unwrap_or("module");
                skipped_functions.push(format!("{} / {name} — {}", file.display(), r.diagnosis));
            }
            if is_weak {
                weak_count += 1;
            }
            match r.status {
                DiagnosticStatus::Proved => proved_count += 1,
                DiagnosticStatus::ContractViolation | DiagnosticStatus::VacuousContract => {
                    violation_count += 1;
                }
                DiagnosticStatus::ParseError
                | DiagnosticStatus::TypeError
                | DiagnosticStatus::EffectViolation
                | DiagnosticStatus::UnresolvedHole
                | DiagnosticStatus::Unknown => {
                    error_count += 1;
                }
                DiagnosticStatus::Skipped if r.has_contracts => {
                    error_count += 1;
                }
                DiagnosticStatus::Sampled if strict => {
                    error_count += 1;
                }
                _ => {}
            }
        }

        if emit_cert.is_some() {
            let functions = reports
                .iter()
                .map(|r| CertifiedFunction {
                    name: r
                        .function_name
                        .clone()
                        .unwrap_or_else(|| "module".to_owned()),
                    status: format!("{:?}", r.status),
                    has_contracts: r.has_contracts,
                    obligations_checked: r.obligations_checked,
                    falsification_status: r
                        .falsification
                        .as_ref()
                        .map(|f| format!("{:?}", f.status)),
                    mutants_killed: r.falsification.as_ref().map(|f| f.mutants_killed),
                    mutants_tested: r.falsification.as_ref().map(|f| f.mutants_tested),
                    mutants_equivalent: r.falsification.as_ref().map(|f| f.mutants_equivalent),
                    mutants_total_generated: r
                        .falsification
                        .as_ref()
                        .map(|f| f.mutants_total_generated),
                })
                .collect();
            let canonical_entry = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
            let mut imported_files = Vec::new();
            let mut ast_module_hash = None;
            if let Some((ref module, ref loaded_paths)) = loaded_module_info {
                ast_module_hash = Some(compute_module_hash(module).as_str().to_owned());
                for dep_path in loaded_paths {
                    if dep_path == &canonical_entry {
                        continue;
                    }
                    let portable_path = canonical_cwd
                        .as_ref()
                        .and_then(|cwd| dep_path.strip_prefix(cwd).ok())
                        .map_or_else(
                            || sarif::format_artifact_uri(dep_path),
                            sarif::format_artifact_uri,
                        );
                    let dep_bytes = fs::read(dep_path).map_err(|source| CliError::ReadSource {
                        path: dep_path.clone(),
                        source,
                    })?;
                    imported_files.push(CertifiedImport {
                        path: portable_path,
                        source_sha256: sha256_hex(&dep_bytes),
                    });
                }
            }
            certified_files.push(CertifiedFile {
                path: sarif::format_artifact_uri(file),
                source_sha256: sha256_hex(&raw_bytes),
                ast_module_hash,
                imported_files,
                functions,
            });
        }

        match format {
            OutputFormat::Json => {
                if single_file_mode {
                    let json_text =
                        serde_json::to_string_pretty(&reports).map_err(CliError::Serialize)?;
                    println!("{json_text}");
                } else {
                    json_entries.push(serde_json::json!({
                        "file": file.display().to_string(),
                        "reports": reports,
                    }));
                }
            }
            OutputFormat::Sarif => {
                sarif_entries.push((sarif::format_artifact_uri(file), source, reports));
            }
            OutputFormat::Text => {
                println!("Verifying `{}` using {}...", file.display(), solver_name);
                for r in &reports {
                    let func_name = r.function_name.as_deref().unwrap_or("module");
                    match r.status {
                        DiagnosticStatus::Proved => {
                            println!("  [PROVED] {func_name} (formally proved by SMT solver)");
                        }
                        DiagnosticStatus::Tested => {
                            println!(
                                "  [TESTED] {func_name} (verified on deterministic test vectors)"
                            );
                        }
                        DiagnosticStatus::VacuousContract => {
                            println!(
                                "  [VACUOUS_FAIL] {func_name} - Contract is vacuously true: {}",
                                r.diagnosis
                            );
                        }
                        DiagnosticStatus::Sampled => {
                            if strict {
                                println!("  [SAMPLED_FAIL] {func_name} (only sampled; --strict requires formal Z3 proof)");
                            } else {
                                println!("  [SAMPLED] {func_name} (passed grid test, install Z3 for formal proof)");
                            }
                        }
                        DiagnosticStatus::Skipped => {
                            if r.has_contracts {
                                println!("  [SKIPPED_FAIL] {func_name} - Has formal contracts but was skipped (Fail-Closed)");
                            } else {
                                println!("  [SKIPPED] {func_name} - {}", r.diagnosis);
                            }
                        }
                        DiagnosticStatus::Unknown => {
                            println!("  [UNKNOWN] {func_name} - {}", r.diagnosis);
                        }
                        DiagnosticStatus::ContractViolation => {
                            println!("  [VIOLATION] {func_name} - {}", r.diagnosis);
                            if let Some(ce) = &r.counter_example {
                                println!("    Counter-Example: {ce}");
                            }
                            for ob in &r.obligations {
                                if matches!(ob.outcome, ObligationOutcome::Failed { .. }) {
                                    println!(
                                        "    Failed obligation [{:?}]: {} ({})",
                                        ob.kind, ob.description, ob.id
                                    );
                                }
                            }
                        }
                        DiagnosticStatus::TypeError => {
                            println!("  [TYPE_ERROR] {func_name} - {}", r.diagnosis);
                        }
                        DiagnosticStatus::EffectViolation => {
                            println!("  [EFFECT_ERROR] {func_name} - {}", r.diagnosis);
                        }
                        DiagnosticStatus::ParseError => {
                            println!("  [PARSE_ERROR] {}", r.diagnosis);
                            if let Err(err) = parse_module(&source) {
                                println!("{}", format_parse_error_snippet(file, &source, &err));
                            }
                        }
                        DiagnosticStatus::UnresolvedHole => {
                            println!("  [UNRESOLVED_HOLE] {func_name} - {}", r.diagnosis);
                        }
                    }
                    if let Some(f) = &r.falsification {
                        let trunc_note = if f.mutants_total_generated
                            > f.mutants_tested.saturating_add(f.mutants_equivalent)
                        {
                            format!(
                                " (truncated from {} generated mutant(s); pass --max-mutants to inspect more)",
                                f.mutants_total_generated
                            )
                        } else {
                            String::new()
                        };
                        match f.status {
                            FalsificationStatus::WeakContract => {
                                println!(
                                    "    WEAK CONTRACT WARNING: {}/{} mutant(s) survived mutation testing ({} killed){trunc_note}",
                                    f.surviving_mutants.len(),
                                    f.mutants_tested,
                                    f.mutants_killed
                                );
                                for m in &f.surviving_mutants {
                                    println!(
                                        "      - [{}] {} => `{}`",
                                        m.proof_level, m.mutation, m.mutated_expr
                                    );
                                }
                            }
                            FalsificationStatus::Strong => {
                                println!(
                                    "    [CONTRACT_STRONG] {}/{} mutant(s) killed{trunc_note}",
                                    f.mutants_killed, f.mutants_tested
                                );
                            }
                            FalsificationStatus::Skipped => {
                                println!("    [FALSIFICATION_SKIPPED] {}{trunc_note}", f.summary);
                            }
                        }
                    }
                }
            }
        }
    }

    match format {
        OutputFormat::Json => {
            if !single_file_mode {
                let json_text =
                    serde_json::to_string_pretty(&json_entries).map_err(CliError::Serialize)?;
                println!("{json_text}");
            }
        }
        OutputFormat::Sarif => {
            let sarif_doc = sarif::build_sarif_report(&sarif_entries, strict, fail_on_weak);
            let sarif_text =
                serde_json::to_string_pretty(&sarif_doc).map_err(CliError::Serialize)?;
            println!("{sarif_text}");
        }
        OutputFormat::Text => {
            println!(
                "Summary: {} file(s), {proved_count} proved, {violation_count} violation(s), {weak_count} weak, {error_count} error(s)",
                files.len()
            );
            for skipped in skipped_functions {
                println!("  Skipped: {skipped}");
            }
        }
    }

    if all_ok {
        if let Some(cert_path) = emit_cert {
            let cert = ProofCertificate {
                schema_version: String::new(),
                axiom_version: env!("CARGO_PKG_VERSION").to_owned(),
                verification_profile: CURRENT_VERIFICATION_PROFILE.to_owned(),
                verification_profile_hash: current_verification_profile_hash().as_str().to_owned(),
                solver: CertSolverInfo {
                    name: if solver_identity.available {
                        "z3".to_owned()
                    } else {
                        solver_identity.backend.clone()
                    },
                    version: solver_identity.version.clone(),
                    sha256: solver_identity.sha256.clone(),
                },
                strict,
                contract_strength_checked: run_falsification,
                files: certified_files,
                certificate_sha256: String::new(),
            }
            .seal();

            if let Some(parent) = cert_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                fs::create_dir_all(parent).map_err(|source| CliError::CreateDirectory {
                    path: parent.to_owned(),
                    source,
                })?;
            }
            let cert_json = serde_json::to_string_pretty(&cert).map_err(CliError::Serialize)?;
            fs::write(cert_path, cert_json).map_err(|source| CliError::WriteFile {
                path: cert_path.to_owned(),
                source,
            })?;
            if format == OutputFormat::Text {
                println!("Wrote proof certificate to {}", cert_path.display());
            }
        }
        Ok(())
    } else {
        Err(CliError::VerificationFailed)
    }
}

fn export_smt2(file: &Path, output: Option<&Path>) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;

    let mut combined_smt =
        String::from("; Standard SMT-LIB2 export generated by Axiom Toolchain\n\n");
    let mut exported_count = 0;

    for func in &module.functions {
        let has_return_invariant = module.type_has_record_invariants(&func.return_type);
        if !func.effects.is_empty()
            || (func.ensures.is_empty() && !has_return_invariant)
            || (func.is_ghost && func.ensures.is_empty() && !has_return_invariant)
        {
            continue;
        }
        match generate_smtlib2_with_module(func, Some(&module)) {
            Ok(query) => {
                combined_smt.push_str(&format!("; === Function: {} ===\n", func.name));
                combined_smt.push_str(&query);
                combined_smt.push_str("\n\n");
                exported_count += 1;
            }
            Err(err) => {
                eprintln!(
                    "warning: could not export SMT-LIB2 for `{}`: {err}",
                    func.name
                );
            }
        }
    }

    if let Some(output) = output {
        fs::write(output, combined_smt).map_err(|source| CliError::WriteFile {
            path: output.to_owned(),
            source,
        })?;
        println!(
            "Exported {} SMT-LIB2 verification query/queries to {}",
            exported_count,
            output.display()
        );
    } else {
        io::stdout()
            .write_all(combined_smt.as_bytes())
            .map_err(|source| CliError::WriteFile {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
    }

    Ok(())
}

fn normalized_relative_path(path: &Path, root_dir: &Path) -> String {
    let rel = path.strip_prefix(root_dir).unwrap_or(path);
    rel.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn sanitize_prefix_stem(rel_str: &str) -> String {
    let without_ext = rel_str.strip_suffix(".ax").unwrap_or(rel_str);
    let mut out = String::with_capacity(without_ext.len() + 2);
    for ch in without_ext.chars() {
        if ch == '/' {
            out.push_str("__");
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphabetic() {
        out.insert_str(0, "m_");
    }
    out
}

fn extract_hole_tasks_with_sources(
    entry_file: &Path,
    module: &axiom_ast::Module,
    loaded_paths: &[PathBuf],
) -> Vec<HoleTask> {
    let canonical_entry = fs::canonicalize(entry_file).unwrap_or_else(|_| entry_file.to_path_buf());
    let root_dir = canonical_entry
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut owned_sources: Vec<(String, Option<String>)> = Vec::new();
    let mut entry_source: Option<String> = None;

    for path in loaded_paths {
        let Ok(src) = fs::read_to_string(path) else {
            continue;
        };
        if path == &canonical_entry {
            entry_source = Some(src);
        } else {
            let rel_str = normalized_relative_path(path, &root_dir);
            let stem = sanitize_prefix_stem(&rel_str);
            owned_sources.push((src, Some(stem)));
        }
    }
    if entry_source.is_none() {
        if let Ok(src) = fs::read_to_string(entry_file) {
            entry_source = Some(src);
        }
    }
    // Entry file gets `None` prefix and runs last so it overrides any unprefixed collision.
    if let Some(src) = entry_source {
        owned_sources.push((src, None));
    }

    let source_refs: Vec<(&str, Option<&str>)> = owned_sources
        .iter()
        .map(|(src, prefix)| (src.as_str(), prefix.as_deref()))
        .collect();
    extract_holes_with_sources(module, &source_refs)
}

fn extract(file: &Path, out_dir: Option<&Path>) -> Result<(), CliError> {
    let (module, loaded_paths) = load_module_for_cli(file)?;
    let tasks = extract_hole_tasks_with_sources(file, &module, &loaded_paths);

    if let Some(out_dir) = out_dir {
        write_hole_tasks(out_dir, &tasks)?;
        println!(
            "extracted {} hole task(s) to {}",
            tasks.len(),
            out_dir.display()
        );
    } else {
        let json = serde_json::to_string_pretty(&tasks).map_err(CliError::Serialize)?;
        println!("{json}");
    }
    Ok(())
}

fn write_hole_tasks(out_dir: &Path, tasks: &[HoleTask]) -> Result<(), CliError> {
    fs::create_dir_all(out_dir).map_err(|source| CliError::CreateDirectory {
        path: out_dir.to_owned(),
        source,
    })?;

    for task in tasks {
        let filename = if task.hole_id == "hole" || task.hole_id.is_empty() {
            &task.target_function
        } else {
            &task.hole_id
        };
        let path = out_dir.join(format!("{filename}.json"));
        let mut json = task.to_json_pretty();
        json.push('\n');
        fs::write(&path, json).map_err(|source| CliError::WriteFile { path, source })?;
    }
    Ok(())
}

fn load_module_for_cli(file: &Path) -> Result<(axiom_ast::Module, Vec<PathBuf>), CliError> {
    load_module_with_imports(file).map_err(|source| CliError::Load {
        path: file.to_owned(),
        source,
    })
}

fn enforce_code_emission_gate(
    module: &axiom_ast::Module,
    unsafe_unverified: bool,
) -> Result<bool, CliError> {
    enforce_typed_gate(&axiom_ast::TypedModule::resolve(module), unsafe_unverified)
}

fn enforce_typed_gate(
    typed: &axiom_ast::TypedModule,
    unsafe_unverified: bool,
) -> Result<bool, CliError> {
    let module = typed.module();
    // Always enforce effect isolation and static type soundness (including duplicate
    // declarations and ghost-call restrictions), even for uncontracted functions.
    if let Err(err) = check_module_effects(module) {
        return Err(CliError::EffectViolation(err.to_string()));
    }

    let holes = extract_holes(module);
    if holes.is_empty() {
        if let Err(err) = axiom_diagnostics::typecheck::check_typed_module(typed) {
            return Err(CliError::TypeError(format!(
                "in `{}`: {}",
                err.function_name, err.message
            )));
        }
    } else if unsafe_unverified {
        if let Err(err) = axiom_diagnostics::typecheck::check_module_types_skip_holes(module) {
            return Err(CliError::TypeError(format!(
                "in `{}`: {}",
                err.function_name, err.message
            )));
        }
    } else {
        return Err(CliError::UnverifiedContracts {
            message: format!(
                "module contains unresolved hole `?{}`. Pass `--unsafe-unverified` to override.",
                holes[0].hole_id
            ),
        });
    }

    let has_contracted = module
        .functions
        .iter()
        .any(|f| module.has_effective_contracts(f));

    if !axiom_diagnostics::evaluate_emit_gate(unsafe_unverified, has_contracted, false) {
        let functions: Vec<_> = module.functions.iter().collect();
        let smt_results: std::collections::HashMap<_, _> =
            axiom_smt::obligations::VerificationBatch::prepare()
                .verify_typed(typed, &functions, false, 0)
                .into_iter()
                .map(|(name, result, _, _)| (name, result))
                .collect();
        for f in &module.functions {
            let f_has_contracts = module.has_effective_contracts(f);
            let smt_result = smt_results.get(&f.name);
            let is_proved = matches!(smt_result, Some(axiom_smt::SmtResult::Proved { .. }));
            if !axiom_diagnostics::evaluate_emit_gate(unsafe_unverified, f_has_contracts, is_proved)
            {
                let reason = match smt_result {
                    Some(axiom_smt::SmtResult::CounterExample(ce)) => {
                        format!("counter-example found: {ce}")
                    }
                    Some(axiom_smt::SmtResult::VacuousContract { reason }) => {
                        format!("vacuous contract: {reason}")
                    }
                    Some(axiom_smt::SmtResult::Skipped(reason)) => {
                        format!("verification skipped: {reason}")
                    }
                    Some(axiom_smt::SmtResult::Unknown(reason)) => {
                        format!("solver unknown: {reason}")
                    }
                    Some(axiom_smt::SmtResult::Sampled { .. }) => {
                        "only discretely sampled, not mathematically proved".into()
                    }
                    None => "no verification result".into(),
                    _ => unreachable!(),
                };
                return Err(CliError::UnverifiedContracts {
                    message: format!(
                        "function `{}` has formal contracts that are NOT proved ({reason}). Pass `--unsafe-unverified` to override.",
                        f.name
                    ),
                });
            }
        }
    }

    Ok(has_contracted)
}

fn verify_and_transpile_module(
    file: &Path,
    module: &axiom_ast::Module,
    unsafe_unverified: bool,
) -> Result<String, CliError> {
    let typed = axiom_ast::TypedModule::resolve(module);
    let has_contracted = enforce_typed_gate(&typed, unsafe_unverified)?;

    let mut rust = transpile_typed(&typed).map_err(|source| CliError::Transpile {
        path: file.to_owned(),
        source,
    })?;

    if unsafe_unverified {
        rust = format!(
            "// WARNING: Generated with --unsafe-unverified, contracts are NOT formally proved.\n{rust}"
        );
    } else if has_contracted {
        rust = format!(
            "// [Axiom Verification Receipt] All formal contracts proved by SMT solver.\n{rust}"
        );
    }

    if !unsafe_unverified {
        let unverified: Vec<_> = module
            .functions
            .iter()
            .filter(|f| !f.is_ghost && !module.has_effective_contracts(f))
            .map(|f| f.name.as_str())
            .collect();
        if !unverified.is_empty() {
            rust = format!(
                "// Unverified functions: {} (no standalone contract)\n{rust}",
                unverified.join(", ")
            );
        }
    }
    Ok(rust)
}

fn emit_rust(file: &Path, output: Option<&Path>, unsafe_unverified: bool) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;
    let rust = verify_and_transpile_module(file, &module, unsafe_unverified)?;

    if let Some(output) = output {
        fs::write(output, rust).map_err(|source| CliError::WriteFile {
            path: output.to_owned(),
            source,
        })?;
    } else {
        io::stdout()
            .write_all(rust.as_bytes())
            .map_err(|source| CliError::WriteFile {
                path: PathBuf::from("<stdout>"),
                source,
            })?;
    }
    Ok(())
}

fn compile_and_run(file: &Path, unsafe_unverified: bool) -> Result<(), CliError> {
    let (module, _) = load_module_for_cli(file)?;
    let rust = verify_and_transpile_module(file, &module, unsafe_unverified)?;
    let build_dir = TemporaryBuildDirectory::create()?;
    let rust_path = build_dir.path.join("main.rs");
    let executable_path = build_dir
        .path
        .join(format!("axiom-program{}", std::env::consts::EXE_SUFFIX));
    fs::write(&rust_path, rust).map_err(|source| CliError::WriteFile {
        path: rust_path.clone(),
        source,
    })?;

    let compile_status = Command::new("rustc")
        .arg("--edition=2021")
        .arg(&rust_path)
        .arg("-o")
        .arg(&executable_path)
        .status()
        .map_err(CliError::RustCompiler)?;
    if !compile_status.success() {
        return Err(CliError::RustCompilationFailed(compile_status.code()));
    }

    let program_status =
        Command::new(&executable_path)
            .status()
            .map_err(|source| CliError::Execute {
                path: executable_path,
                source,
            })?;
    if !program_status.success() {
        return Err(CliError::ProgramFailed(program_status.code()));
    }
    Ok(())
}

fn read_source(path: &Path) -> Result<String, CliError> {
    fs::read_to_string(path).map_err(|source| CliError::ReadSource {
        path: path.to_owned(),
        source,
    })
}

fn format_exit_code(code: Option<i32>) -> String {
    code.map_or_else(|| "no exit code".into(), |code| format!("exit code {code}"))
}

struct TemporaryBuildDirectory {
    path: PathBuf,
}

impl TemporaryBuildDirectory {
    fn create() -> Result<Self, CliError> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("axiom-run-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).map_err(|source| CliError::CreateDirectory {
            path: path.clone(),
            source,
        })?;
        Ok(Self { path })
    }
}

impl Drop for TemporaryBuildDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_task_pool(
    file: &Path,
    db: Option<&Path>,
    policy: PoolVerificationPolicy,
) -> Result<AgentTaskPool, CliError> {
    let pool = if let Some(db_path) = db {
        AgentTaskPool::open_persisted(file, db_path).map_err(CliError::Pool)?
    } else {
        AgentTaskPool::from_file(file).map_err(CliError::Pool)?
    };
    Ok(pool.with_policy(policy))
}

fn handle_pool_action(action: PoolAction) -> Result<(), CliError> {
    match action {
        PoolAction::InspectCandidate {
            file,
            hole,
            expr,
            db,
            strict,
            json,
        } => {
            let (module, paths) = load_module_for_cli(&file)?;
            if !extract_holes(&module)
                .iter()
                .any(|task| task.hole_id == hole)
            {
                return Err(CliError::Pool(PoolError::UnknownHole(hole)));
            }
            let sources = paths
                .iter()
                .map(|path| {
                    Ok((
                        path.to_string_lossy(),
                        sha256_hex(read_source(path)?.as_bytes()),
                    ))
                })
                .collect::<Result<Vec<_>, CliError>>()?;
            // Opening the pool itself would initialize a missing DB and may persist migrations.
            let initial = compute_module_hash(&module);
            let mut root = initial.clone();
            if let Some(path) = &db {
                if path.try_exists().map_err(|source| CliError::ReadSource {
                    path: path.clone(),
                    source,
                })? {
                    root = AstDatabase::read_snapshot(path)
                        .map_err(|source| CliError::OpenDatabase {
                            path: path.clone(),
                            source,
                        })?
                        .current_root()
                        .unwrap_or(initial);
                }
            }
            let context = axiom_db::compute_hash(
                "context",
                &(
                    sources,
                    root,
                    &hole,
                    strict,
                    current_verification_profile_hash(),
                    resolve_solver_identity(),
                ),
            );
            let text = read_source(&expr)?;
            let parsed = axiom_parser::parse_strict_expr(&text);
            let ast = parsed.as_ref().ok().map(axiom_db::compute_expr_hash);
            if json {
                let mut uses_mul_div_floor = false;
                let mut rejection = None;
                match parsed {
                    Ok(tree) => axiom_ast::visit_expr(&tree, &mut |node| {
                        if let axiom_ast::Expr::Call { callee, .. } = node {
                            uses_mul_div_floor |= matches!(callee.as_ref(), axiom_ast::Expr::Ident(name) if name == "mul_div_floor");
                        }
                    }),
                    Err(err) => {
                        rejection = axiom_agent_pool::SubmitOutcomeDto::from_pool_error(
                            &hole,
                            &PoolError::Parse(err),
                            &text,
                        );
                    }
                }
                println!(
                    "{}",
                    serde_json::json!({
                        "context_digest": context,
                        "ast_digest": ast,
                        "uses_mul_div_floor": uses_mul_div_floor,
                        "parse_rejection": rejection,
                    })
                );
            } else {
                println!(
                    "Context {context}, candidate {}",
                    ast.map_or_else(|| "invalid".to_owned(), |id| id.to_string())
                );
            }
            Ok(())
        }
        PoolAction::Status {
            file,
            db,
            strict,
            json,
        } => {
            let policy = if strict {
                PoolVerificationPolicy::StrictProved
            } else {
                PoolVerificationPolicy::Permissive
            };
            let pool = create_task_pool(&file, db.as_deref(), policy)?;
            let all_tasks = pool.all_tasks();
            let pending = pool.pending_hole_ids();
            if json {
                let task_dtos: Vec<serde_json::Value> = all_tasks
                    .iter()
                    .map(|task| {
                        let status = pool
                            .hole_status(&task.hole_id)
                            .unwrap_or(axiom_agent_pool::HoleStatus::Unresolved);
                        let env = pool.envelope_for_hole(&task.hole_id);
                        serde_json::json!({
                            "hole_id": task.hole_id,
                            "target_function": task.target_function,
                            "status": match status {
                                axiom_agent_pool::HoleStatus::Verified => "VERIFIED",
                                axiom_agent_pool::HoleStatus::Provisional => "PROVISIONAL",
                                axiom_agent_pool::HoleStatus::Unresolved => "UNRESOLVED",
                            },
                            "allowed_effects": task.allowed_effects,
                            "envelope": env,
                        })
                    })
                    .collect();
                let status_dto = serde_json::json!({
                    "file": file.display().to_string(),
                    "db": db.as_ref().map(|p| p.display().to_string()),
                    "policy": format!("{:?}", pool.policy()),
                    "total_tasks": all_tasks.len(),
                    "pending_holes": pending.len(),
                    "tasks": task_dtos,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status_dto).map_err(CliError::Serialize)?
                );
            } else {
                println!("Axiom Task Pool: {}", file.display());
                if let Some(db_path) = db {
                    println!("Database: {}", db_path.display());
                }
                println!("Policy: {:?}", pool.policy());
                println!("Total Tasks: {}", all_tasks.len());
                println!("Pending Holes: {}", pending.len());
                for task in all_tasks {
                    let status = pool
                        .hole_status(&task.hole_id)
                        .unwrap_or(axiom_agent_pool::HoleStatus::Unresolved);
                    let status_str = match status {
                        axiom_agent_pool::HoleStatus::Verified => "[VERIFIED]",
                        axiom_agent_pool::HoleStatus::Provisional => "[PROVISIONAL]",
                        axiom_agent_pool::HoleStatus::Unresolved => "[UNRESOLVED]",
                    };
                    let eff_str = if task.allowed_effects.is_empty() {
                        "pure".to_string()
                    } else {
                        format!("effects: [{}]", task.allowed_effects.join(", "))
                    };
                    println!(
                        "  {} ?{} in function `{}` ({})",
                        status_str, task.hole_id, task.target_function, eff_str
                    );
                }
            }
            Ok(())
        }
        PoolAction::Submit {
            file,
            hole,
            expr,
            db,
            strict,
            json,
        } => {
            let solution_expr = if Path::new(&expr).exists() {
                fs::read_to_string(&expr).map_err(|source| CliError::ReadSource {
                    path: PathBuf::from(&expr),
                    source,
                })?
            } else {
                expr
            };
            let policy = if strict {
                PoolVerificationPolicy::StrictProved
            } else {
                PoolVerificationPolicy::Permissive
            };
            let mut pool = create_task_pool(&file, db.as_deref(), policy)?;
            if !json {
                println!(
                    "Submitting candidate solution for hole `?{hole}` in `{}`...",
                    file.display()
                );
            }
            let outcome =
                match pool.submit_solution_with_outcome(&hole, &solution_expr, "axiom-worker") {
                    Ok(outcome) => outcome,
                    Err(pool_err) => {
                        if let Some(dto) = axiom_agent_pool::SubmitOutcomeDto::from_pool_error(
                            &hole,
                            &pool_err,
                            &solution_expr,
                        ) {
                            if json {
                                println!(
                                    "{}",
                                    serde_json::to_string_pretty(&dto)
                                        .map_err(CliError::Serialize)?
                                );
                            }
                            let mut message = dto.reason.unwrap_or_else(|| pool_err.to_string());
                            if !json {
                                if let Some(hint) = dto.repair_hint {
                                    message.push_str(&format!("\nRepair hint: {hint}"));
                                }
                            }
                            return Err(CliError::HoleVerificationRejected(message));
                        }
                        return Err(CliError::Pool(pool_err));
                    }
                };

            let dto = outcome.to_dto(&hole);
            render_submit_outcome(&dto, json, strict)
        }
        PoolAction::Assemble {
            file,
            solutions,
            output,
            db,
            strict,
        } => {
            let policy = if strict {
                PoolVerificationPolicy::StrictProved
            } else {
                PoolVerificationPolicy::Permissive
            };
            let mut pool = create_task_pool(&file, db.as_deref(), policy)?;
            let mut applied_solutions: Option<std::collections::HashMap<String, String>> = None;
            if let Some(solutions_path) = solutions {
                let sol_content =
                    fs::read_to_string(&solutions_path).map_err(|source| CliError::ReadSource {
                        path: solutions_path.clone(),
                        source,
                    })?;
                let map: std::collections::HashMap<String, String> =
                    serde_json::from_str(&sol_content).map_err(CliError::Serialize)?;
                for (hole_id, expr_str) in &map {
                    println!("Applying solution for ?{hole_id}...");
                    let res = pool
                        .submit_solution(hole_id, expr_str)
                        .map_err(CliError::Pool)?;
                    match res {
                        SmtResult::CounterExample(inputs) => {
                            return Err(CliError::HoleVerificationRejected(format!(
                                "counter-example for ?{hole_id} with inputs: {inputs}"
                            )));
                        }
                        SmtResult::Unknown(reason) | SmtResult::Skipped(reason) => {
                            return Err(CliError::HoleVerificationRejected(format!(
                                "verification failed for ?{hole_id}: {reason}"
                            )));
                        }
                        _ => {}
                    }
                }
                applied_solutions = Some(map);
            }
            let verified_module = pool.assemble_verified_module().map_err(CliError::Pool)?;
            let patched_source = applied_solutions.as_ref().and_then(|map| {
                if map.is_empty() {
                    return None;
                }
                let mut src = read_source(&file).ok()?;
                let mut hole_ids: Vec<&String> = map.keys().collect();
                hole_ids.sort();
                for hole_id in hole_ids {
                    let expr_str = &map[hole_id];
                    src = axiom_agent_pool::patch_hole_in_source(&src, hole_id, expr_str).ok()?;
                }
                let parsed = axiom_parser::parse_file_with_imports(&src).ok()?;
                if extract_holes(&parsed.module).is_empty() {
                    Some(src)
                } else {
                    None
                }
            });
            let assembled_source =
                patched_source.unwrap_or_else(|| export_module_to_source(&verified_module));
            if let Some(out_path) = output {
                fs::write(&out_path, &assembled_source).map_err(|source| CliError::WriteFile {
                    path: out_path.clone(),
                    source,
                })?;
                println!(
                    "Assembled verified module written to `{}`",
                    out_path.display()
                );
            } else {
                print!("{assembled_source}");
            }
            Ok(())
        }
        PoolAction::Solve {
            file,
            hole,
            engine,
            model,
            base_url,
            api_key_env,
            temperature,
            timeout_secs,
            max_steps,
            feedback_mode,
            no_repeat_hints,
            db,
            strict,
            apply,
            json,
        } => {
            let policy = if strict {
                PoolVerificationPolicy::StrictProved
            } else {
                PoolVerificationPolicy::Permissive
            };
            let mut pool = create_task_pool(&file, db.as_deref(), policy)?;
            if !json {
                println!(
                    "Solving hole `?{hole}` in `{}` using engine `{engine}` (max steps: {max_steps})...",
                    file.display()
                );
            }

            let config = axiom_agent_pool::SolveConfig {
                engine,
                model,
                base_url,
                api_key_env,
                temperature,
                timeout_secs,
                max_steps,
            };
            let outcome = axiom_agent_pool::llm::solve_and_heal_report_with_feedback(
                &mut pool,
                &hole,
                &config,
                !no_repeat_hints,
                feedback_mode,
            )
            .map_err(CliError::Pool)?;

            if outcome.success && apply {
                let sol = outcome.final_solution.as_deref().ok_or_else(|| {
                    CliError::HoleVerificationRejected(
                        "solver reported success without a final solution".into(),
                    )
                })?;
                let (_, loaded_paths) = load_module_for_cli(&file)?;
                let mut seen = std::collections::HashSet::new();
                let mut candidate_paths = Vec::new();
                let canonical_entry = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
                seen.insert(canonical_entry);
                candidate_paths.push(file.clone());
                for path in loaded_paths {
                    let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if seen.insert(canonical) {
                        candidate_paths.push(path);
                    }
                }

                let mut matches = Vec::new();
                for candidate in candidate_paths {
                    let source = read_source(&candidate)?;
                    match axiom_agent_pool::patch_hole_in_source(&source, &hole, sol) {
                        Ok(patched) => matches.push((candidate, patched)),
                        Err(PoolError::UnknownHole(_)) => continue,
                        Err(err) => return Err(CliError::Pool(err)),
                    }
                }

                let (target_path, patched) = match matches.len() {
                    1 => matches.pop().expect("len checked as 1"),
                    0 => {
                        return Err(CliError::HoleVerificationRejected(format!(
                            "hole `?{hole}` was not found in `{}` or any of its imported files",
                            file.display()
                        )));
                    }
                    _ => {
                        let matched_list = matches
                            .iter()
                            .map(|(p, _)| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        return Err(CliError::HoleVerificationRejected(format!(
                            "hole `?{hole}` matched in multiple files ({matched_list}); expected exactly 1 file"
                        )));
                    }
                };

                pool.ensure_current_sources().map_err(CliError::Pool)?;
                write_file_atomic(&target_path, &patched)?;
                if json {
                    eprintln!(
                        "Applied verified solution for `?{hole}` to `{}` (comments preserved).",
                        target_path.display()
                    );
                } else {
                    println!(
                        "Applied verified solution for `?{hole}` to `{}` (comments preserved).",
                        target_path.display()
                    );
                }
            }

            if json {
                let json_str =
                    serde_json::to_string_pretty(&outcome).map_err(CliError::Serialize)?;
                println!("{json_str}");
            } else {
                println!("Auto-Heal Summary for ?{}:", outcome.hole_id);
                println!(
                    "  Status:      {}",
                    if outcome.success {
                        "SUCCESS (Verified)"
                    } else {
                        "FAILED"
                    }
                );
                println!("  Total Steps: {}", outcome.total_steps);
                println!("  Stop reason: {:?}", outcome.stop_reason);
                if let Some(reason) = &outcome.infrastructure_error {
                    println!("  Infrastructure: {reason}");
                }
                println!("  Model calls: {}", outcome.model_calls);
                println!("  Feedback mode: {:?}", outcome.feedback_mode);
                println!("  Prompt bytes per call: {:?}", outcome.prompt_bytes);
                println!("  Strict submissions: {}", outcome.strict_submissions);
                println!("  Duplicate candidates: {}", outcome.duplicate_candidates);
                println!("  Strategy switches: {}", outcome.strategy_switches);
                let tokens = outcome
                    .usage
                    .total_tokens
                    .map_or_else(|| "unknown".into(), |n| n.to_string());
                println!("  Total tokens: {tokens}");
                if let Some(step) = outcome.history.last().filter(|step| step.proved) {
                    println!("  Solution:    {}", step.candidate_solution);
                }
                println!("  Healing Trajectory:");
                for step in &outcome.history {
                    println!(
                        "    Step {}: status={:?}, proved={}, candidate=`{}`",
                        step.step, step.status, step.proved, step.candidate_solution
                    );
                    if let Some(ce) = &step.counter_example {
                        println!("      Counterexample: {ce}");
                    }
                    print_failed_obligations(&step.failed_obligations, "      ");
                }
            }

            if outcome.success {
                Ok(())
            } else {
                Err(CliError::HoleVerificationRejected(format!(
                    "no verified solution after {} calls ({:?})",
                    outcome.model_calls, outcome.stop_reason
                )))
            }
        }
    }
}

fn print_failed_obligations(obligations: &[axiom_agent_pool::ObligationReport], indent: &str) {
    if obligations.is_empty() {
        return;
    }
    println!("{indent}Failed obligations:");
    for ob in obligations {
        println!("{indent}  - [{}] {:?}: {}", ob.id, ob.kind, ob.description);
        match &ob.outcome {
            ObligationOutcome::Failed { counter_example } => {
                println!("{indent}      Counter-example: {counter_example}");
            }
            ObligationOutcome::Unknown(reason) => {
                println!("{indent}      Unknown reason: {reason}");
            }
            ObligationOutcome::Skipped(reason) => {
                println!("{indent}      Skipped reason: {reason}");
            }
            ObligationOutcome::Proved => {}
        }
    }
}

fn render_submit_outcome(
    dto: &axiom_agent_pool::SubmitOutcomeDto,
    json: bool,
    strict: bool,
) -> Result<(), CliError> {
    if json {
        let json_str = serde_json::to_string_pretty(dto).map_err(CliError::Serialize)?;
        println!("{json_str}");
    } else {
        for ev in &dto.cas_events {
            match ev {
                axiom_agent_pool::CasEvent::StaleRootDetected { expected, current } => {
                    println!(
                        "[CAS_EVENT:STALE_ROOT_DETECTED] expected: {:?}, current: {:?}",
                        expected, current
                    );
                }
                axiom_agent_pool::CasEvent::RebaseSucceeded {
                    rebased_root,
                    attempts,
                } => {
                    println!(
                        "[CAS_EVENT:REBASE_SUCCEEDED] rebased to root: {} (attempts: {})",
                        rebased_root, attempts
                    );
                }
                axiom_agent_pool::CasEvent::Ast3WayRebaseSucceeded {
                    rebased_root,
                    cascade_verified_count,
                } => {
                    println!(
                        "[CAS_EVENT:AST_3WAY_REBASE_SUCCEEDED] rebased to root: {} (cascade verified: {} functions)",
                        rebased_root, cascade_verified_count
                    );
                }
                axiom_agent_pool::CasEvent::AstMergeConflict {
                    conflict_count,
                    summary,
                } => {
                    println!(
                        "[CAS_EVENT:AST_MERGE_CONFLICT] {conflict_count} structural conflict(s) detected:\n{summary}"
                    );
                }
                axiom_agent_pool::CasEvent::CascadeVerificationFailed {
                    failed_functions,
                    reasons,
                } => {
                    println!(
                        "[CAS_EVENT:CASCADE_VERIFICATION_FAILED] {} downstream function(s) failed contracts:",
                        failed_functions.len()
                    );
                    for r in reasons {
                        println!("  - {r}");
                    }
                }
            }
        }

        match dto.status {
            axiom_agent_pool::SubmitStatus::Accepted => {
                let solver = dto.solver.as_deref().unwrap_or("Z3");
                let version = dto.solver_version.as_deref().unwrap_or("unknown");
                let obligations = dto.obligations_checked.unwrap_or(0);
                println!(
                    "[ACCEPTED] Hole `?{}` formally verified with SMT proof ({solver} v{version}, obligations: {obligations}).",
                    dto.hole
                );
                if dto.upgraded_to_verified {
                    println!("  [UPGRADED] Successfully upgraded hole status from provisional draft to verified.");
                }
            }
            axiom_agent_pool::SubmitStatus::Provisional => {
                let points = dto.obligations_checked.unwrap_or(0);
                if strict {
                    println!(
                        "[REJECTED] Verification sampled {points} points but strict formal proof is required."
                    );
                } else {
                    println!(
                        "[ACCEPTED] Hole `?{}` verified via sampling ({points} points checked).",
                        dto.hole
                    );
                }
            }
            axiom_agent_pool::SubmitStatus::Rejected => {
                if let Some(ce) = &dto.counter_example {
                    println!("[REJECTED] SMT counter-example found");
                    println!("Counter-example inputs: {ce}");
                } else {
                    println!(
                        "[REJECTED] SMT verification failed: {}",
                        dto.reason.as_deref().unwrap_or("contract violated")
                    );
                }
            }
            axiom_agent_pool::SubmitStatus::Unknown => {
                println!(
                    "[REJECTED] SMT solver returned unknown: {}",
                    dto.reason.as_deref().unwrap_or("unknown")
                );
            }
            axiom_agent_pool::SubmitStatus::Skipped => {
                println!(
                    "[REJECTED] Verification skipped: {}",
                    dto.reason.as_deref().unwrap_or("skipped")
                );
            }
        }
        print_failed_obligations(&dto.failed_obligations, "");
        if let Some(hint) = &dto.repair_hint {
            println!("Repair hint: {hint}");
        }
    }

    match dto.status {
        axiom_agent_pool::SubmitStatus::Accepted => Ok(()),
        axiom_agent_pool::SubmitStatus::Provisional if !strict => Ok(()),
        axiom_agent_pool::SubmitStatus::Provisional => Err(CliError::HoleVerificationRejected(
            dto.reason
                .clone()
                .unwrap_or_else(|| "strict formal proof required".to_string()),
        )),
        _ => Err(CliError::HoleVerificationRejected(
            dto.reason
                .clone()
                .unwrap_or_else(|| "verification rejected".to_string()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_solver_info_cli_json_and_plain() {
        let cli_json = Cli::try_parse_from(["axiom", "solver-info", "--json"]).unwrap();
        assert!(run(cli_json).is_ok());

        let cli_plain = Cli::try_parse_from(["axiom", "solver-info"]).unwrap();
        assert!(run(cli_plain).is_ok());
    }
}
