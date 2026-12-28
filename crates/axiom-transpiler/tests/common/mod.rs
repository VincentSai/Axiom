#![allow(dead_code)]

//! Reusable SMT-vs-Rust differential verification harness for `axiom-transpiler` integration tests.
//!
//! Each test binary that declares `mod common;` can:
//! - Parse single-file Axiom source (`parse_source`) or multi-file modules with `import`s (`load_module`).
//! - Verify functions with Z3 (`verify_function`, `verify_all_contracted`, `require_z3`).
//! - Transpile to Rust (`transpile_module`) and compile with strict warnings (`-D warnings`,
//!   `-D non-fmt-panics`) under either `-C debug-assertions=yes` or `-C debug-assertions=no`.
//! - Execute probe binaries and Z3 counterexample replays inside isolated RAII temp directories
//!   that are always cleaned up on drop (including on panic).

use axiom_ast::Module;
use axiom_parser::{load_module_with_imports, parse_module};
use axiom_smt::{
    find_z3_executable, verify_function_with_obligations, CounterExample, ObligationReport,
    SmtResult,
};
use axiom_transpiler::transpile_to_rust;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

/// Controls `-C debug-assertions=...` when compiling transpiled Rust probes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugAssertions {
    Enabled,
    Disabled,
}

impl DebugAssertions {
    fn rustc_flag(self) -> &'static str {
        match self {
            Self::Enabled => "debug-assertions=yes",
            Self::Disabled => "debug-assertions=no",
        }
    }
}

/// RAII temporary directory that is always removed on drop, even when a test panics.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after Unix epoch")
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "axiom_diff_{label}_{}_{nonce}_{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("failed to create temp directory");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write_file(&self, rel_path: &str, contents: &str) -> PathBuf {
        let full = self.path.join(rel_path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("failed to create parent directory");
        }
        fs::write(&full, contents).expect("failed to write temp file");
        full
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Verification summary for a single function under `verify_function_with_obligations`.
#[derive(Debug, Clone)]
pub struct FunctionVerification {
    pub name: String,
    pub result: SmtResult,
    pub obligations: Vec<ObligationReport>,
}

/// Returns `true` if a Z3 executable is available in the environment.
pub fn has_z3() -> bool {
    find_z3_executable().is_some()
}

/// Fails immediately if Z3 is not installed.
pub fn require_z3(suite_name: &str) {
    assert!(
        has_z3(),
        "Z3 executable is required for differential suite `{suite_name}`"
    );
}

/// Parses a single-file Axiom source string.
pub fn parse_source(source: &str) -> Module {
    parse_module(source)
        .unwrap_or_else(|err| panic!("failed to parse Axiom module: {err}\n{source}"))
}

/// Loads a multi-file Axiom module starting at `entry_path` using `load_module_with_imports`.
pub fn load_module(entry_path: &Path) -> (Module, Vec<PathBuf>) {
    load_module_with_imports(entry_path).unwrap_or_else(|err| {
        panic!(
            "failed to load multi-file Axiom module `{}`: {err}",
            entry_path.display()
        )
    })
}

/// Writes a set of `(relative_path, source)` files into an isolated temp directory and loads
/// `entry_rel_path` through `load_module_with_imports`.
pub fn parse_multifile(files: &[(&str, &str)], entry_rel_path: &str) -> (Module, Vec<PathBuf>) {
    let temp = TempDir::new("multifile");
    let mut entry = None;
    for &(rel, src) in files {
        let path = temp.write_file(rel, src);
        if rel == entry_rel_path {
            entry = Some(path);
        }
    }
    let entry_path = entry.unwrap_or_else(|| {
        panic!("entry path `{entry_rel_path}` not found in provided multifile map")
    });
    load_module(&entry_path)
}

/// Verifies a single named function in `module` with per-obligation reporting.
pub fn verify_function(module: &Module, func_name: &str) -> FunctionVerification {
    let func = module
        .functions
        .iter()
        .find(|f| f.name == func_name)
        .unwrap_or_else(|| panic!("function `{func_name}` not found in module"));
    let (result, obligations) = verify_function_with_obligations(func, module);
    FunctionVerification {
        name: func.name.clone(),
        result,
        obligations,
    }
}

/// Returns `true` when `func` has explicit contracts or a return-type record invariant
/// (including nested `List<Record>` element invariants).
pub fn has_effective_contracts(module: &Module, func_name: &str) -> bool {
    let func = module
        .functions
        .iter()
        .find(|f| f.name == func_name)
        .unwrap_or_else(|| panic!("function `{func_name}` not found in module"));
    func.has_contracts()
        || !module
            .expand_record_invariants_for_var("result", &func.return_type)
            .is_empty()
        || type_contains_record_invariant(module, &func.return_type)
}

fn type_contains_record_invariant(module: &Module, ty: &axiom_ast::Type) -> bool {
    let mut visiting = std::collections::HashSet::new();
    type_contains_record_invariant_inner(module, ty, &mut visiting)
}

fn type_contains_record_invariant_inner(
    module: &Module,
    ty: &axiom_ast::Type,
    visiting: &mut std::collections::HashSet<String>,
) -> bool {
    if let Some(inner) = ty.as_list_inner() {
        return type_contains_record_invariant_inner(module, &inner, visiting);
    }
    let axiom_ast::Type::Custom(name) = ty else {
        return false;
    };
    if !visiting.insert(name.clone()) {
        return false;
    }
    let found = module.types.iter().any(|def| match def {
        axiom_ast::TypeDef::Record {
            name: rec_name,
            fields,
            invariants,
        } if rec_name == name => {
            !invariants.is_empty()
                || fields
                    .iter()
                    .any(|f| type_contains_record_invariant_inner(module, &f.ty, visiting))
        }
        _ => false,
    });
    visiting.remove(name);
    found
}

/// Verifies every non-ghost contracted function in `module` and asserts Z3 proves all of them.
pub fn verify_all_proved(module: &Module) -> HashMap<String, FunctionVerification> {
    let z3_available = has_z3();
    let mut results = HashMap::new();
    for func in module.functions.iter().filter(|f| !f.is_ghost) {
        if !has_effective_contracts(module, &func.name) {
            continue;
        }
        let (result, obligations) = verify_function_with_obligations(func, module);
        if z3_available {
            assert!(
                result.is_proved(),
                "expected Z3 to prove `{}`, got: {result:?}\nobligations: {obligations:#?}",
                func.name
            );
        } else {
            assert!(
                !matches!(
                    result,
                    SmtResult::CounterExample(_) | SmtResult::VacuousContract { .. }
                ),
                "unexpected verification failure for `{}` without Z3: {result:?}",
                func.name
            );
        }
        results.insert(
            func.name.clone(),
            FunctionVerification {
                name: func.name.clone(),
                result,
                obligations,
            },
        );
    }
    results
}

/// Transpiles a parsed Axiom module to Rust.
pub fn transpile_module(module: &Module) -> String {
    transpile_to_rust(module).unwrap_or_else(|err| panic!("failed to transpile module: {err}"))
}

/// Compiles `module_rust` with a `fn main()` probe body using
/// `rustc --edition=2021 -D warnings -D non-fmt-panics -C debug-assertions=<yes|no>`,
/// executes it inside an isolated temp directory, and cleans up the directory before returning.
pub fn compile_and_run_probe(
    name: &str,
    module_rust: &str,
    main_body: &str,
    debug_assertions: DebugAssertions,
) -> Output {
    let temp = TempDir::new(name);
    let rust_path = temp.path().join(format!("{name}.rs"));
    let exe_path = temp.path().join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    });
    let full_source =
        format!("#![allow(dead_code)]\n{module_rust}\nfn main() {{\n{main_body}\n}}\n");
    fs::write(&rust_path, &full_source).expect("failed to write probe Rust source");

    let compiled = Command::new("rustc")
        .args([
            "--edition=2021",
            "-D",
            "warnings",
            "-D",
            "non-fmt-panics",
            "-C",
            debug_assertions.rustc_flag(),
        ])
        .arg(&rust_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("failed to execute rustc");

    assert!(
        compiled.status.success(),
        "rustc --edition=2021 -D warnings -D non-fmt-panics -C {} failed for probe `{name}`:\n\
         --- source ---\n{full_source}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        debug_assertions.rustc_flag(),
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );

    Command::new(&exe_path)
        .output()
        .expect("failed to execute compiled probe binary")
}

/// Compiles and runs the same probe under both `debug-assertions=yes` and `debug-assertions=no`,
/// asserting both exit successfully and produce identical stdout.
pub fn assert_debug_and_release_parity(
    name: &str,
    module_rust: &str,
    main_body: &str,
) -> Vec<String> {
    let debug_out = compile_and_run_probe(
        &format!("{name}_debug"),
        module_rust,
        main_body,
        DebugAssertions::Enabled,
    );
    assert!(
        debug_out.status.success(),
        "debug probe `{name}` failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&debug_out.stdout),
        String::from_utf8_lossy(&debug_out.stderr)
    );

    let release_out = compile_and_run_probe(
        &format!("{name}_release"),
        module_rust,
        main_body,
        DebugAssertions::Disabled,
    );
    assert!(
        release_out.status.success(),
        "release probe `{name}` failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&release_out.stdout),
        String::from_utf8_lossy(&release_out.stderr)
    );

    let debug_lines: Vec<String> = String::from_utf8_lossy(&debug_out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .collect();
    let release_lines: Vec<String> = String::from_utf8_lossy(&release_out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .collect();

    assert_eq!(
        debug_lines, release_lines,
        "debug vs release stdout mismatch for probe `{name}`"
    );
    debug_lines
}

/// Runs a `catch_unwind` probe harness in debug mode and returns `name -> outcome`
/// where outcome is either `"NO_PANIC"` or `"PANIC:<message>"`.
pub fn run_panic_probes(
    name: &str,
    module_rust: &str,
    cases_body: &str,
) -> HashMap<String, String> {
    let main_body = format!(
        r#"
    fn check_panics(name: &str, f: impl FnOnce()) -> String {{
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {{
            Ok(()) => format!("{{name}}=NO_PANIC"),
            Err(payload) => {{
                let msg = if let Some(s) = payload.downcast_ref::<&str>() {{
                    (*s).to_string()
                }} else if let Some(s) = payload.downcast_ref::<String>() {{
                    s.clone()
                }} else {{
                    String::from("<non-string panic>")
                }};
                format!("{{name}}=PANIC:{{msg}}")
            }}
        }}
    }}
{cases_body}
"#
    );

    let output = compile_and_run_probe(name, module_rust, &main_body, DebugAssertions::Enabled);
    assert!(
        output.status.success(),
        "panic probe runner `{name}` itself exited non-zero:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            line.trim()
                .split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// Asserts that a panic probe outcome recorded a panic containing `expected_substr`.
pub fn assert_panicked_with(
    results: &HashMap<String, String>,
    probe_name: &str,
    expected_substr: &str,
) {
    let status = results
        .get(probe_name)
        .map(String::as_str)
        .unwrap_or("<missing>");
    assert!(
        status.starts_with("PANIC:") && status.contains(expected_substr),
        "probe `{probe_name}` did not trigger expected panic (`{expected_substr}`): got `{status}`"
    );
}

/// Extracts an exact integer counterexample binding from Z3's scalar `CounterExample` map.
/// Falls back to `default` when Z3 did not emit that symbol (e.g. unconstrained or Seq-sorted).
pub fn ce_i64(ce: &CounterExample, key: &str, default: i64) -> i64 {
    match ce.get(key) {
        Some(&v) => {
            assert!(
                v.is_finite() && v.fract() == 0.0,
                "expected exact integer counterexample for `{key}`, got {v} in {ce:?}"
            );
            assert!(
                v >= i64::MIN as f64 && v <= i64::MAX as f64,
                "counterexample `{key}` = {v} out of i64 range in {ce:?}"
            );
            v as i64
        }
        None => default,
    }
}
