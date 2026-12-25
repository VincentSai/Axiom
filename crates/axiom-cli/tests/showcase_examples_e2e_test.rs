use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

const COMPLETE_SHOWCASES: &[&str] = &["escrow_ledger.ax", "rbac_policy.ax", "rate_limiter.ax"];

#[test]
fn complete_showcase_examples_verify_strict_and_compile_to_rust() {
    let temp = TestDirectory::new("complete");

    for file_name in COMPLETE_SHOWCASES {
        let source = example_path(file_name);
        assert!(
            source.is_file(),
            "showcase example missing: {}",
            source.display()
        );

        let verify_out = axiom(&[
            "verify",
            "--strict",
            "--check-contract-strength",
            "--fail-on-weak",
            path_text(&source),
        ]);
        assert_success(&verify_out, &format!("verify {file_name}"));
        let stdout = String::from_utf8_lossy(&verify_out.stdout);
        assert!(
            stdout.contains("[PROVED]"),
            "expected [PROVED] for {file_name}, got:\n{stdout}"
        );
        assert!(
            stdout.contains("[CONTRACT_STRONG]"),
            "expected [CONTRACT_STRONG] for {file_name}, got:\n{stdout}"
        );
        assert!(
            !stdout.contains("WEAK CONTRACT WARNING"),
            "unexpected WEAK CONTRACT WARNING for {file_name}, got:\n{stdout}"
        );
        for line in stdout.lines() {
            if line.contains("[SKIPPED]") {
                assert!(
                    line.contains("ghost helper function has no standalone contract"),
                    "unexpected non-ghost [SKIPPED] for {file_name}: {line}\nfull stdout:\n{stdout}"
                );
            }
        }
        assert!(
            !stdout.contains("[UNKNOWN]"),
            "unexpected [UNKNOWN] for {file_name}, got:\n{stdout}"
        );

        let stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("example stem should be UTF-8");
        let emitted_rs = temp.path().join(format!("{stem}.rs"));
        let emit_out = axiom(&[
            "emit-rust",
            path_text(&source),
            "-o",
            path_text(&emitted_rs),
        ]);
        assert_success(&emit_out, &format!("emit-rust {file_name}"));
        let emitted_code =
            fs::read_to_string(&emitted_rs).expect("emitted Rust file should be readable");
        assert!(
            emitted_code.contains(
                "// [Axiom Verification Receipt] All formal contracts proved by SMT solver."
            ),
            "expected verification receipt in emitted Rust for {file_name}, got:\n{emitted_code}"
        );

        let out_rlib = temp.path().join(format!("lib{stem}.rlib"));
        let rustc_out = Command::new("rustc")
            .args([
                "--edition=2021",
                "-D",
                "warnings",
                "-C",
                "debug-assertions=yes",
                "--crate-type=lib",
                path_text(&emitted_rs),
                "-o",
                path_text(&out_rlib),
            ])
            .output()
            .expect("rustc should run");
        assert_success(&rustc_out, &format!("rustc {stem}.rs"));
    }
}

#[test]
fn hole_quickstart_extracts_and_self_heals_strict() {
    let temp = TestDirectory::new("hole_quickstart");
    let source = example_path("hole_quickstart.ax");
    assert!(
        source.is_file(),
        "showcase example missing: {}",
        source.display()
    );

    let holes_dir = temp.path().join("holes");
    let extract_out = axiom(&[
        "extract-holes",
        path_text(&source),
        "--out-dir",
        path_text(&holes_dir),
    ]);
    assert_success(&extract_out, "extract-holes hole_quickstart.ax");
    let extract_stdout = String::from_utf8_lossy(&extract_out.stdout);
    let hole_json = holes_dir.join("abs_hole.json");
    assert!(
        hole_json.is_file() || extract_stdout.contains("abs_hole"),
        "expected abs_hole to be extracted, stdout:\n{extract_stdout}"
    );

    let db_path = temp.path().join("astdb.json");
    let solve_out = axiom(&[
        "pool",
        "solve",
        path_text(&source),
        "--hole",
        "abs_hole",
        "--engine",
        "mock",
        "--max-steps",
        "3",
        "--db",
        path_text(&db_path),
        "--strict",
    ]);
    assert_success(&solve_out, "pool solve hole_quickstart.ax");
    let solve_stdout = String::from_utf8_lossy(&solve_out.stdout);
    assert!(
        solve_stdout.contains("proved=true"),
        "expected strict proved synthesis in pool solve output, got:\n{solve_stdout}"
    );

    let assembled = temp.path().join("hole_quickstart_solved.ax");
    let assemble_out = axiom(&[
        "pool",
        "assemble",
        path_text(&source),
        "--db",
        path_text(&db_path),
        "-o",
        path_text(&assembled),
        "--strict",
    ]);
    assert_success(&assemble_out, "pool assemble hole_quickstart.ax");

    let verify_out = axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--fail-on-weak",
        path_text(&assembled),
    ]);
    assert_success(&verify_out, "verify solved hole_quickstart.ax");
    let verify_stdout = String::from_utf8_lossy(&verify_out.stdout);
    assert!(
        verify_stdout.contains("[PROVED]"),
        "expected [PROVED] on solved hole_quickstart.ax, got:\n{verify_stdout}"
    );
    assert!(
        verify_stdout.contains("[CONTRACT_STRONG]"),
        "expected [CONTRACT_STRONG] on solved hole_quickstart.ax, got:\n{verify_stdout}"
    );
}

fn example_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join(name)
}

fn axiom(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(arguments)
        .output()
        .expect("axiom CLI should start")
}

fn assert_success(output: &Output, label: &str) {
    assert!(
        output.status.success(),
        "{label} failed with status {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn path_text(path: &Path) -> &str {
    path.to_str().expect("path should be valid UTF-8")
}

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new(tag: &str) -> Self {
        let sequence = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "axiom-showcase-e2e-{tag}-{}-{sequence}",
            std::process::id()
        ));
        if path.exists() {
            fs::remove_dir_all(&path).expect("stale temp directory should be removable");
        }
        fs::create_dir_all(&path).expect("temp directory should be created");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
