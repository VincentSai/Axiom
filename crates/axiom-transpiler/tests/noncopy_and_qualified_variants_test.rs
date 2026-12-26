use axiom_transpiler::transpile_source_to_rust;
use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_temp_dir(label: &str) -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after Unix epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "axiom_noncopy_{label}_{}_{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("failed to create temp dir");
    dir
}

#[test]
fn noncopy_debug_assert_ownership_compiles_and_runs_in_debug_and_release() {
    let source = r#"
        type Account = {
            owner: String,
            balance: Int,
        } invariant {
            balance >= 0,
        }

        fn unwrap_or_default(opt: Option<Account>, fallback: Account) -> Account
            requires {
                match opt {
                    Some(v) => v.balance >= 0,
                    None => true,
                },
                fallback.balance >= 0,
            }
            ensures {
                result.balance >= 0,
                match opt {
                    Some(v) => result == v,
                    None => result == fallback,
                },
            }
        {
            match opt {
                Some(v) => v,
                None => fallback,
            }
        }

        fn wrap_account(acc: Account) -> Option<Account>
            requires {
                acc.balance >= 0,
            }
            ensures {
                result == Option.Some(acc),
                match result {
                    Some(v) => v.balance == acc.balance,
                    None => false,
                },
                result is Option.Some,
            }
        {
            Option.Some(acc)
        }

        fn keep_or_none(opt: Option<Account>) -> Option<Account>
            requires {
                match opt {
                    Some(v) => v.balance >= 0,
                    None => true,
                },
            }
            ensures {
                result == opt,
                match result {
                    Some(v) => v.balance >= 0,
                    None => true,
                },
                match opt {
                    Some(_) => result is Option.Some,
                    None => result is Option.None,
                },
            }
        {
            opt
        }

        fn try_wrap_result(acc: Account, ok_flag: Bool) -> Result<Account, String>
            requires {
                acc.balance >= 0,
            }
            ensures {
                ok_flag => result == Result.Ok(acc),
                ok_flag => result is Result.Ok,
                !ok_flag => result is Result.Err,
                match result {
                    Ok(v) => v.balance == acc.balance,
                    Err(msg) => msg != "",
                },
            }
        {
            match ok_flag {
                true => Result.Ok(acc),
                false => Result.Err("rejected"),
            }
        }

        fn identity_list(xs: List<Int>) -> List<Int>
            requires {
                xs == xs,
            }
            ensures {
                result == xs,
                result == result,
            }
        {
            xs
        }

        fn copy_only(lhs: Int, rhs: Int) -> Int
            requires { lhs >= 0, rhs >= 0 }
            ensures { result == lhs + rhs }
        {
            lhs + rhs
        }

        fn check_bad_return(acc: Account) -> Account
            ensures {
                result.balance > acc.balance,
            }
        {
            acc
        }

        fn eq_accounts(a: Account, b: Account) -> Bool
            requires {
                a == a,
                b == b,
            }
            ensures {
                result == (a == b),
            }
        {
            a == b
        }
    "#;

    let rust = transpile_source_to_rust(source).expect("module should transpile");

    // Non-Copy struct must derive Clone, PartialEq (NOT Copy).
    assert!(
        rust.contains("#[derive(Debug, Clone, PartialEq)]\npub struct Account"),
        "Account must derive Clone without Copy:\n{rust}"
    );
    // Pre-body snapshot must be gated behind #[cfg(debug_assertions)] for non-Copy params used in ensures.
    assert!(
        rust.contains("#[cfg(debug_assertions)]\n    let __axiom_pre_acc = acc.clone();"),
        "missing pre-body snapshot for non-Copy param `acc`:\n{rust}"
    );
    assert!(
        rust.contains("#[cfg(debug_assertions)]\n    let __axiom_pre_opt = opt.clone();"),
        "missing pre-body snapshot for non-Copy param `opt`:\n{rust}"
    );
    assert!(
        rust.contains("#[cfg(debug_assertions)]\n    let __axiom_pre_xs = xs.clone();"),
        "missing pre-body snapshot for List<Int> param `xs`:\n{rust}"
    );
    // Copy-only function must stay plain debug_assert! without block wrapping or snapshots.
    assert!(
        rust.contains("    debug_assert!(lhs >= 0, \"requires clause failed: lhs >= 0\");"),
        "Copy-only requires should stay plain debug_assert!:\n{rust}"
    );
    assert!(
        rust.contains(
            "    debug_assert!(result == lhs + rhs, \"ensures clause failed: result == lhs + rhs\");"
        ),
        "Copy-only ensures should stay plain debug_assert!:\n{rust}"
    );
    assert!(
        !rust.contains("__axiom_pre_lhs"),
        "Copy param `lhs` must not be snapshotted:\n{rust}"
    );
    assert!(
        !rust.contains("__axiom_pre_rhs"),
        "Copy param `rhs` must not be snapshotted:\n{rust}"
    );
    // Return invariant and ensures must clone non-Copy result independently.
    assert!(
        rust.contains("let result = result.clone();"),
        "non-Copy result must be cloned in ensures/return invariants:\n{rust}"
    );

    let temp_dir = make_temp_dir("ownership");

    // 1. Compile as lib with -D warnings and debug assertions ON.
    let lib_path = temp_dir.join("lib_check.rs");
    let lib_source = format!("#![allow(dead_code)]\n{rust}");
    fs::write(&lib_path, &lib_source).expect("failed to write lib source");

    let debug_lib = Command::new("rustc")
        .args([
            "--edition=2021",
            "-D",
            "warnings",
            "-C",
            "debug-assertions=yes",
            "--crate-type=lib",
        ])
        .arg(&lib_path)
        .arg("--out-dir")
        .arg(&temp_dir)
        .output()
        .expect("failed to run rustc (debug lib)");
    assert!(
        debug_lib.status.success(),
        "rustc debug lib failed:\n--- source ---\n{lib_source}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&debug_lib.stderr)
    );

    // 2. Compile as lib with -D warnings and debug assertions OFF (zero overhead / no unused warnings).
    let release_lib = Command::new("rustc")
        .args([
            "--edition=2021",
            "-D",
            "warnings",
            "-C",
            "debug-assertions=no",
            "--crate-type=lib",
        ])
        .arg(&lib_path)
        .arg("--out-dir")
        .arg(&temp_dir)
        .output()
        .expect("failed to run rustc (release lib)");
    assert!(
        release_lib.status.success(),
        "rustc release lib failed:\n--- source ---\n{lib_source}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&release_lib.stderr)
    );

    // 3. Compile and run a rustc --test binary with debug assertions ON.
    let test_harness = r#"
#[cfg(test)]
mod tests {
    use super::*;

    fn acct(owner: &str, balance: i64) -> Account {
        Account {
            owner: owner.to_string(),
            balance,
        }
    }

    #[test]
    fn unwrap_some_and_none() {
        let a = acct("alice", 100);
        let b = acct("bob", 50);
        assert_eq!(unwrap_or_default(Some(a.clone()), b.clone()), a);
        assert_eq!(unwrap_or_default(None, b.clone()), b);
    }

    #[test]
    fn wrap_and_keep_option() {
        let a = acct("carol", 25);
        assert_eq!(wrap_account(a.clone()), Some(a.clone()));
        assert_eq!(keep_or_none(Some(a.clone())), Some(a));
        assert_eq!(keep_or_none(None), None);
    }

    #[test]
    fn result_ok_and_err() {
        let a = acct("dave", 75);
        assert_eq!(try_wrap_result(a.clone(), true), Ok(a.clone()));
        assert_eq!(try_wrap_result(a, false), Err("rejected".to_string()));
    }

    #[test]
    fn list_and_eq_accounts() {
        assert_eq!(identity_list(vec![1, 2, 3]), vec![1, 2, 3]);
        assert!(eq_accounts(acct("eve", 10), acct("eve", 10)));
        assert!(!eq_accounts(acct("eve", 10), acct("frank", 10)));
        assert_eq!(copy_only(3, 4), 7);
    }

    #[test]
    #[should_panic(expected = "ensures clause failed")]
    fn bad_return_triggers_ensures_panic() {
        let _ = check_bad_return(acct("zoe", 10));
    }

    #[test]
    #[should_panic(expected = "type invariant failed for `Account` on parameter `acc`")]
    fn negative_balance_triggers_param_invariant_panic() {
        let _ = wrap_account(acct("bad", -1));
    }
}
"#;
    let test_path = temp_dir.join("runtime_tests.rs");
    let test_exe = temp_dir.join(if cfg!(windows) {
        "runtime_tests.exe"
    } else {
        "runtime_tests"
    });
    fs::write(&test_path, format!("{lib_source}\n{test_harness}")).expect("failed to write tests");

    let compile_tests = Command::new("rustc")
        .args([
            "--edition=2021",
            "--test",
            "-D",
            "warnings",
            "-C",
            "debug-assertions=yes",
        ])
        .arg(&test_path)
        .arg("-o")
        .arg(&test_exe)
        .output()
        .expect("failed to compile rustc --test");
    assert!(
        compile_tests.status.success(),
        "rustc --test compile failed:\n{}",
        String::from_utf8_lossy(&compile_tests.stderr)
    );

    let run_tests = Command::new(&test_exe)
        .output()
        .expect("failed to run runtime test binary");
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        run_tests.status.success(),
        "runtime tests failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run_tests.stdout),
        String::from_utf8_lossy(&run_tests.stderr)
    );
}

#[test]
fn qualified_option_and_result_constructors_and_is_patterns_transpile_and_run() {
    let source = r#"
        fn make_some(x: Int) -> Option<Int> {
            Option.Some(x)
        }

        fn make_none() -> Option<Int> {
            Option.None
        }

        fn make_ok(x: Int) -> Result<Int, String> {
            Result.Ok(x)
        }

        fn make_err(msg: String) -> Result<Int, String> {
            Result.Err(msg)
        }

        fn check_opt_some(o: Option<Int>) -> Bool {
            o is Option.Some
        }

        fn check_opt_none(o: Option<Int>) -> Bool {
            o is Option.None
        }

        fn check_res_ok(r: Result<Int, String>) -> Bool {
            r is Result.Ok
        }

        fn check_res_err(r: Result<Int, String>) -> Bool {
            r is Result.Err
        }

        fn check_opt_roundtrip(x: Int) -> Option<Int>
            ensures {
                result == Option.Some(x),
                result is Option.Some,
            }
        {
            Option.Some(x)
        }
    "#;

    let rust = transpile_source_to_rust(source).expect("qualified Option/Result should transpile");
    assert!(rust.contains("Option::Some(x)"), "got:\n{rust}");
    assert!(rust.contains("Option::None"), "got:\n{rust}");
    assert!(rust.contains("Result::Ok(x)"), "got:\n{rust}");
    assert!(rust.contains("Result::Err(msg)"), "got:\n{rust}");
    assert!(
        rust.contains("matches!(o, Option::Some(..))"),
        "got:\n{rust}"
    );
    assert!(rust.contains("matches!(o, Option::None)"), "got:\n{rust}");
    assert!(rust.contains("matches!(r, Result::Ok(..))"), "got:\n{rust}");
    assert!(
        rust.contains("matches!(r, Result::Err(..))"),
        "got:\n{rust}"
    );

    let temp_dir = make_temp_dir("qualified_variants");
    let test_path = temp_dir.join("qualified_variants.rs");
    let test_exe = temp_dir.join(if cfg!(windows) {
        "qualified_variants.exe"
    } else {
        "qualified_variants"
    });
    let test_harness = r#"
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_and_is_predicates() {
        assert_eq!(make_some(42), Some(42));
        assert_eq!(make_none(), None);
        assert_eq!(make_ok(7), Ok(7));
        assert_eq!(make_err("oops".to_string()), Err("oops".to_string()));

        assert!(check_opt_some(Some(1)));
        assert!(!check_opt_some(None));
        assert!(check_opt_none(None));
        assert!(!check_opt_none(Some(1)));

        assert!(check_res_ok(Ok(1)));
        assert!(!check_res_ok(Err("e".to_string())));
        assert!(check_res_err(Err("e".to_string())));
        assert!(!check_res_err(Ok(1)));

        assert_eq!(check_opt_roundtrip(99), Some(99));
    }
}
"#;
    fs::write(
        &test_path,
        format!("#![allow(dead_code)]\n{rust}\n{test_harness}"),
    )
    .expect("failed to write qualified variants test");

    let compile = Command::new("rustc")
        .args([
            "--edition=2021",
            "--test",
            "-D",
            "warnings",
            "-C",
            "debug-assertions=yes",
        ])
        .arg(&test_path)
        .arg("-o")
        .arg(&test_exe)
        .output()
        .expect("failed to compile rustc --test");
    assert!(
        compile.status.success(),
        "rustc --test compile failed:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = Command::new(&test_exe)
        .output()
        .expect("failed to run qualified variants test binary");
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        run.status.success(),
        "qualified variants test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
}
