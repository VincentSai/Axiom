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
        "axiom_list_quant_{label}_{}_{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("failed to create temp dir");
    dir
}

#[test]
fn list_and_quantifier_transpile_compile_and_run() {
    let source = r#"
        type Account = {
            owner: String,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn empty_ints() -> List<Int>
            ensures {
                len(result) == 0,
            }
        {
            []
        }

        fn sample_ints() -> List<Int>
            ensures {
                result.len() == 3,
                forall i in 0..len(result) { result[i] > 0 },
                exists i in 0..result.len() { result[i] == 2 },
            }
        {
            [1, 2, 3]
        }

        fn sample_decimals() -> List<Decimal>
            ensures {
                len(result) == 2,
                forall i in 0..len(result) { result[i] >= 0.0d },
            }
        {
            [1.5d, 2.25d]
        }

        fn get_int(xs: List<Int>, i: Int) -> Int
            requires {
                i >= 0,
                i < len(xs),
            }
            ensures {
                result == xs[i],
            }
        {
            xs[i]
        }

        fn get_decimal_scaled(xs: List<Decimal>, i: Int) -> Decimal
            requires {
                i >= 0,
                i < xs.len(),
            }
            ensures {
                result == xs[i] * 2,
            }
        {
            xs[i] * 2
        }

        fn append_int(xs: List<Int>, v: Int) -> List<Int>
            ensures {
                len(result) == len(xs) + 1,
                result[len(xs)] == v,
            }
        {
            push(xs, v)
        }

        fn join_ints(xs: List<Int>, ys: List<Int>) -> List<Int>
            ensures {
                len(result) == len(xs) + len(ys),
            }
        {
            concat(xs, ys)
        }

        fn get_account(xs: List<Account>, i: Int) -> Account
            requires {
                i >= 0,
                i < len(xs),
                forall j in 0..len(xs) { xs[j].balance >= 0.0d },
            }
            ensures {
                result == xs[i],
                result.balance >= 0.0d,
            }
        {
            xs[i]
        }

        fn get_account_balance(xs: List<Account>, i: Int) -> Decimal
            requires {
                i >= 0,
                i < xs.len(),
            }
            ensures {
                result == xs[i].balance,
            }
        {
            xs[i].balance
        }

        fn append_account(xs: List<Account>, acc: Account) -> List<Account>
            ensures {
                len(result) == len(xs) + 1,
                result[len(xs)].balance == acc.balance,
            }
        {
            push(xs, acc)
        }

        fn join_accounts(xs: List<Account>, ys: List<Account>) -> List<Account>
            ensures {
                len(result) == len(xs) + len(ys),
            }
        {
            concat(xs, ys)
        }

        fn all_positive(xs: List<Int>) -> Bool
            ensures {
                result == forall i in 0..len(xs) { xs[i] > 0 },
            }
        {
            forall i in 0..len(xs) { xs[i] > 0 }
        }

        fn has_value(xs: List<Int>, target: Int) -> Bool
            ensures {
                result == exists i in 0..xs.len() { xs[i] == target },
            }
        {
            exists i in 0..xs.len() { xs[i] == target }
        }

        fn list_len_plus_one(xs: List<Int>) -> Int
            ensures {
                result == xs.len() + 1,
            }
        {
            xs.len() + 1
        }
    "#;

    let rust = transpile_source_to_rust(source).expect("list/quantifier module should transpile");

    // Verify expected codegen shapes.
    assert!(
        rust.contains("Vec::new()"),
        "expected Vec::new() for []:\n{rust}"
    );
    assert!(
        rust.contains("vec![1, 2, 3]"),
        "expected vec![1, 2, 3]:\n{rust}"
    );
    assert!(
        rust.contains("(xs)[(i) as usize]\n") || rust.contains("(xs)[(i) as usize] "),
        "Copy element List<Int> should index without .clone():\n{rust}"
    );
    assert!(
        !rust.contains("(xs)[(i) as usize].clone() * 2"),
        "Copy element List<Decimal> should index without .clone():\n{rust}"
    );
    assert!(
        rust.contains("(xs)[(i) as usize].clone()"),
        "non-Copy element List<Account> should index with .clone():\n{rust}"
    );
    assert!(
        rust.contains(".all(|i| "),
        "forall should transpile to .all(|i| ...):\n{rust}"
    );
    assert!(
        rust.contains(".any(|i| "),
        "exists should transpile to .any(|i| ...):\n{rust}"
    );
    assert!(
        rust.contains("let mut __axiom_list = (xs).clone(); __axiom_list.push("),
        "push should clone and push:\n{rust}"
    );
    assert!(
        rust.contains("let mut __axiom_list = (xs).clone(); __axiom_list.extend((ys).clone());"),
        "concat should clone and extend:\n{rust}"
    );
    assert!(
        rust.contains("((xs).len() as i64)"),
        "len should cast usize to i64:\n{rust}"
    );

    let temp_dir = make_temp_dir("runtime");
    let lib_path = temp_dir.join("list_quant_lib.rs");
    let lib_source = format!("#![allow(dead_code)]\n{rust}");
    fs::write(&lib_path, &lib_source).expect("failed to write lib source");

    // 1. Compile as lib with debug assertions ON, -D warnings, -D non-fmt-panics (Rust 2021).
    let debug_lib = Command::new("rustc")
        .args([
            "--edition=2021",
            "-D",
            "warnings",
            "-D",
            "non-fmt-panics",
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

    // 2. Compile as lib with debug assertions OFF, -D warnings, -D non-fmt-panics (Rust 2021).
    let release_lib = Command::new("rustc")
        .args([
            "--edition=2021",
            "-D",
            "warnings",
            "-D",
            "non-fmt-panics",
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

    fn acct(owner: &str, balance: Decimal) -> Account {
        Account {
            owner: owner.to_string(),
            balance,
        }
    }

    #[test]
    fn verify_list_and_quantifier_runtime() {
        assert_eq!(empty_ints(), Vec::<i64>::new());
        let ints = sample_ints();
        assert_eq!(ints, vec![1, 2, 3]);
        assert_eq!(sample_decimals(), vec![1_500_000_i64, 2_250_000_i64]);
        assert_eq!(get_int(ints.clone(), 1), 2);
        assert_eq!(get_decimal_scaled(sample_decimals(), 0), 3_000_000_i64);
        assert_eq!(append_int(ints.clone(), 4), vec![1, 2, 3, 4]);
        assert_eq!(join_ints(vec![1, 2], vec![3, 4]), vec![1, 2, 3, 4]);
        assert!(all_positive(vec![1, 2, 3]));
        assert!(!all_positive(vec![1, 0, 3]));
        assert!(has_value(vec![1, 2, 3], 2));
        assert!(!has_value(vec![1, 2, 3], 9));
        assert_eq!(list_len_plus_one(ints), 4);

        let a1 = acct("alice", 100_000_000);
        let a2 = acct("bob", 50_000_000);
        let accounts = vec![a1.clone(), a2.clone()];
        assert_eq!(get_account(accounts.clone(), 0), a1);
        assert_eq!(get_account_balance(accounts.clone(), 1), 50_000_000);
        let a3 = acct("carol", 25_000_000);
        assert_eq!(append_account(accounts.clone(), a3.clone()), vec![a1.clone(), a2.clone(), a3.clone()]);
        assert_eq!(join_accounts(vec![a1.clone()], vec![a2.clone()]), vec![a1, a2]);
    }
}
"#;

    let test_src_path = temp_dir.join("list_quant_test.rs");
    let test_bin_path = temp_dir.join(if cfg!(windows) {
        "list_quant_test.exe"
    } else {
        "list_quant_test"
    });
    fs::write(&test_src_path, format!("{lib_source}\n{test_harness}"))
        .expect("failed to write test harness");

    let build_test = Command::new("rustc")
        .args([
            "--edition=2021",
            "--test",
            "-D",
            "warnings",
            "-D",
            "non-fmt-panics",
            "-C",
            "debug-assertions=yes",
        ])
        .arg(&test_src_path)
        .arg("-o")
        .arg(&test_bin_path)
        .output()
        .expect("failed to compile test harness");
    assert!(
        build_test.status.success(),
        "rustc --test failed:\n--- stderr ---\n{}",
        String::from_utf8_lossy(&build_test.stderr)
    );

    let run_test = Command::new(&test_bin_path)
        .output()
        .expect("failed to run compiled test binary");
    assert!(
        run_test.status.success(),
        "compiled test binary failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run_test.stdout),
        String::from_utf8_lossy(&run_test.stderr)
    );

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn format_assert_message_avoids_non_fmt_panics_in_rust_2018_and_2021() {
    let source = r#"
        type Role =
            | Admin
            | Guest

        type Account = {
            owner: String,
            balance: Int,
        } invariant {
            balance >= 0,
        }

        fn check_braces(role: Role, acc: Account, flag: Bool) -> Account
            requires {
                match role {
                    Role.Admin => acc.balance >= 0,
                    Role.Guest => acc.balance > 0,
                },
                if flag { acc.balance >= 0 } else { acc.balance >= 0 },
            }
            ensures {
                match role {
                    Role.Admin => result == acc,
                    Role.Guest => result.balance >= 1,
                },
                result == Account { owner: acc.owner, balance: acc.balance },
            }
        {
            acc
        }
    "#;

    let rust =
        transpile_source_to_rust(source).expect("module with braced contracts should transpile");
    assert!(
        rust.contains("\"{}\", \"requires clause failed: match role {"),
        "expected literal format arg for braced requires message:\n{rust}"
    );
    assert!(
        rust.contains("\"{}\", \"ensures clause failed: match role {"),
        "expected literal format arg for braced ensures message:\n{rust}"
    );
    assert!(
        !rust.contains("{{"),
        "braces should not be doubled when using `\"{{}}\", msg`:\n{rust}"
    );

    let temp_dir = make_temp_dir("non_fmt_panics");
    let lib_path = temp_dir.join("braced_contracts.rs");
    let lib_source = format!("#![allow(dead_code)]\n{rust}");
    fs::write(&lib_path, &lib_source).expect("failed to write lib source");

    for edition in ["2018", "2021"] {
        for debug_assertions in ["yes", "no"] {
            let output = Command::new("rustc")
                .args([
                    &format!("--edition={edition}"),
                    "--crate-type=lib",
                    "-D",
                    "warnings",
                    "-D",
                    "non-fmt-panics",
                    "-C",
                    &format!("debug-assertions={debug_assertions}"),
                ])
                .arg(&lib_path)
                .arg("--out-dir")
                .arg(&temp_dir)
                .output()
                .expect("failed to run rustc");
            assert!(
                output.status.success(),
                "rustc failed (edition={edition}, debug={debug_assertions}):\n--- source ---\n{lib_source}\n--- stderr ---\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn noncopy_push_and_concat_and_list_decimal_type_alias() {
    let source = r#"
        fn make_prices() -> List<Decimal>
            ensures {
                len(result) == 2,
                result[0] == 1.0d,
                result[1] == 2.5d,
            }
        {
            [1.0d, 2.5d]
        }

        fn nested_index(matrix: List<List<Int>>, r: Int, c: Int) -> Int
            requires {
                r >= 0,
                r < len(matrix),
                c >= 0,
                c < len(matrix[r]),
            }
            ensures {
                result == matrix[r][c],
            }
        {
            matrix[r][c]
        }
    "#;

    let rust =
        transpile_source_to_rust(source).expect("decimal/nested list module should transpile");
    assert!(
        rust.contains("pub type Decimal = i64;"),
        "List<Decimal> literal must trigger Decimal alias:\n{rust}"
    );
    assert!(
        rust.contains("((matrix)[(r) as usize].clone())[(c) as usize]"),
        "nested List<List<Int>> should clone outer row and copy inner Int:\n{rust}"
    );

    let temp_dir = make_temp_dir("decimal_nested");
    let lib_path = temp_dir.join("decimal_nested.rs");
    let lib_source = format!("#![allow(dead_code)]\n{rust}");
    fs::write(&lib_path, &lib_source).expect("failed to write lib source");

    let output = Command::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=lib",
            "-D",
            "warnings",
            "-D",
            "non-fmt-panics",
            "-C",
            "debug-assertions=yes",
        ])
        .arg(&lib_path)
        .arg("--out-dir")
        .arg(&temp_dir)
        .output()
        .expect("failed to run rustc");
    assert!(
        output.status.success(),
        "rustc failed:\n--- source ---\n{lib_source}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let _ = fs::remove_dir_all(&temp_dir);
}
