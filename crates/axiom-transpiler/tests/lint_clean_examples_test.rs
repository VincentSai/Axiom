use axiom_parser::load_module_with_imports;
use axiom_transpiler::{transpile_source_to_rust, transpile_to_rust};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn make_temp_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "axiom_transpiler_lint_{label}_{}_{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("failed to create temp dir");
    dir
}

fn assert_compiles_warning_free(label: &str, rust: &str) {
    let temp_dir = make_temp_dir(label);
    let lib_path = temp_dir.join(format!("{label}.rs"));
    fs::write(&lib_path, rust).expect("failed to write transpiled rust");

    for debug_assertions in ["yes", "no"] {
        let output = Command::new("rustc")
            .args([
                "--crate-type=lib",
                "--edition=2021",
                "-D",
                "warnings",
                "-C",
                &format!("debug-assertions={debug_assertions}"),
            ])
            .arg(&lib_path)
            .arg("--out-dir")
            .arg(&temp_dir)
            .output()
            .expect("failed to invoke rustc");

        assert!(
            output.status.success(),
            "rustc --crate-type lib --edition=2021 -D warnings (debug-assertions={debug_assertions}) failed for `{label}`:\n--- source ---\n{rust}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn namespaced_demo_transpiles_warning_free() {
    let main_path = repo_root().join("examples/namespaced_demo/main.ax");
    let (module, _) =
        load_module_with_imports(&main_path).expect("namespaced_demo/main.ax should load");
    let rust = transpile_to_rust(&module).expect("namespaced_demo should transpile");

    assert!(
        rust.contains("#[allow(non_camel_case_types)]"),
        "expected non_camel_case_types allow on `__` types/traits:\n{rust}"
    );
    assert!(
        rust.contains("#[allow(non_snake_case)]"),
        "expected non_snake_case allow on `__` functions/params:\n{rust}"
    );

    assert_compiles_warning_free("namespaced_demo", &rust);
}

#[test]
fn nested_len_transpiles_warning_free() {
    let source = r#"
        fn nested_len(xss: List<List<Int>>) -> Int
            requires {
                len(xss) > 0,
            }
            ensures {
                result >= 0,
            }
        {
            len(xss[0])
        }
    "#;

    let rust = transpile_source_to_rust(source).expect("nested_len should transpile");
    assert_compiles_warning_free("nested_len", &rust);
}

#[test]
fn double_underscore_param_and_effect_allow_non_snake_case() {
    let source = r#"
        effect my__Logger {
            fn log(x: Int): Int
        }

        fn plain_fn_with_ns_param(foo__bar: Int) -> Int {
            foo__bar + 1
        }

        fn plain_fn_with_ns_effect(x: Int) -> Int
            with [my__Logger]
        {
            my__Logger.log(x)
        }
    "#;

    let rust = transpile_source_to_rust(source).expect("ns param/effect module should transpile");
    assert_compiles_warning_free("ns_param_and_effect", &rust);
}

#[test]
fn all_hole_free_examples_compile_warning_free() {
    let root = repo_root();
    let example_files = [
        "examples/escrow_ledger.ax",
        "examples/game_loop.ax",
        "examples/list_quantifier_demo.ax",
        "examples/option_result_demo.ax",
        "examples/rate_limiter.ax",
        "examples/rbac_policy.ax",
        "examples/transfer.ax",
        "examples/multi_file_ledger/ledger.ax",
    ];

    for rel in example_files {
        let path = root.join(rel);
        let (module, _) =
            load_module_with_imports(&path).unwrap_or_else(|e| panic!("failed to load {rel}: {e}"));
        let rust =
            transpile_to_rust(&module).unwrap_or_else(|e| panic!("failed to transpile {rel}: {e}"));
        let label = rel
            .trim_start_matches("examples/")
            .trim_end_matches(".ax")
            .replace('/', "_");
        assert_compiles_warning_free(&label, &rust);
    }
}
