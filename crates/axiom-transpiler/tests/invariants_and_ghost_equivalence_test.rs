use axiom_parser::parse_module;
use axiom_transpiler::transpile_to_rust;
use std::fs;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const LEDGER_SOURCE: &str = r#"
    type Account = {
        id: Int,
        balance: Decimal,
        limit: Decimal,
    } invariant {
        balance >= 0.0,
        self.limit >= 0.0d,
    }

    ghost fn total_balance(a: Account, b: Account) -> Decimal {
        a.balance + b.balance
    }

    ghost fn is_valid_account(a: Account) -> Bool {
        a.balance >= 0.0
    }

    fn deposit(a: Account, amount: Decimal) -> Account
        requires { amount >= 0.0 }
        ensures { result.balance == a.balance + amount }
    {
        Account {
            id: a.id,
            balance: a.balance + amount,
            limit: a.limit,
        }
    }

    fn withdraw(a: Account, amount: Decimal) -> Account
        ensures { result.id == a.id }
    {
        Account {
            id: a.id,
            balance: a.balance - amount,
            limit: a.limit,
        }
    }

    fn conservation_deposit(a: Account, b: Account, amount: Decimal) -> Account
        requires { amount >= 0.0 }
        ensures { total_balance(result, b) == total_balance(a, b) + amount }
    {
        Account {
            id: a.id,
            balance: a.balance + amount,
            limit: a.limit,
        }
    }

    fn read_balance(a: Account) -> Decimal {
        a.balance
    }
"#;

fn compile_and_run_debug_probe(name: &str, module_rust: &str, main_body: &str) -> Output {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after Unix epoch")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!(
        "axiom_inv_ghost_probe_{name}_{}_{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir).expect("create temp probe dir");

    let rust_path = temp_dir.join(format!("{name}.rs"));
    let exe_path = temp_dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    });
    let full_source =
        format!("#![allow(dead_code)]\n{module_rust}\nfn main() {{\n{main_body}\n}}\n");
    fs::write(&rust_path, full_source).expect("write probe source");

    let compiled = Command::new("rustc")
        .args([
            "--edition=2021",
            "-D",
            "warnings",
            "-C",
            "debug-assertions=yes",
        ])
        .arg(&rust_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("failed to execute rustc");

    assert!(
        compiled.status.success(),
        "rustc -D warnings failed for probe `{name}`:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );

    let output = Command::new(&exe_path)
        .output()
        .expect("failed to execute probe binary");

    let _ = fs::remove_dir_all(&temp_dir);
    output
}

#[test]
fn transpiled_record_invariants_and_ghost_erasure_compile_and_enforce_at_runtime() {
    let module = parse_module(LEDGER_SOURCE).expect("ledger module should parse");
    let rust = transpile_to_rust(&module).expect("ledger module should transpile");

    // Ghost functions and ghost-calling contract clauses must be completely erased.
    assert!(
        !rust.contains("total_balance"),
        "ghost fn `total_balance` must be erased from generated Rust:\n{rust}"
    );
    assert!(
        !rust.contains("is_valid_account"),
        "ghost fn `is_valid_account` must be erased from generated Rust:\n{rust}"
    );

    // Parameter and return record invariants must emit debug_assert! checks.
    assert!(
        rust.contains("type invariant failed for `Account` on parameter `a`"),
        "missing parameter invariant assertion in:\n{rust}"
    );
    assert!(
        rust.contains("return type invariant failed for `Account`"),
        "missing return type invariant assertion in:\n{rust}"
    );

    // 1. Valid calls succeed and compute expected Decimal micros values.
    let ok_output = compile_and_run_debug_probe(
        "valid_calls",
        &rust,
        r#"
    let a = Account { id: 1, balance: 1_500_000, limit: 5_000_000 };
    let b = Account { id: 2, balance: 2_000_000, limit: 5_000_000 };
    let after_deposit = deposit(a, 500_000);
    let after_conservation = conservation_deposit(a, b, 250_000);
    let after_withdraw = withdraw(after_deposit, 1_000_000);
    let bal = read_balance(after_withdraw);
    println!("{},{},{}", after_deposit.balance, after_conservation.balance, bal);
"#,
    );
    assert!(
        ok_output.status.success(),
        "valid probe exited non-zero:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok_output.stdout),
        String::from_utf8_lossy(&ok_output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ok_output.stdout).trim(),
        "2000000,1750000,1000000"
    );

    // 2. Violating a parameter Record invariant (bare field `balance >= 0.0`) panics in debug mode.
    let param_bare_panic = compile_and_run_debug_probe(
        "param_bare_violation",
        &rust,
        r#"
    let bad = Account { id: 1, balance: -1, limit: 0 };
    let _ = read_balance(bad);
"#,
    );
    assert!(
        !param_bare_panic.status.success(),
        "expected debug panic on negative balance parameter"
    );
    let stderr = String::from_utf8_lossy(&param_bare_panic.stderr);
    assert!(
        stderr.contains("type invariant failed for `Account` on parameter `a`"),
        "unexpected panic message:\n{stderr}"
    );

    // 3. Violating a parameter Record invariant (`self.limit >= 0.0d`) panics in debug mode.
    let param_self_panic = compile_and_run_debug_probe(
        "param_self_violation",
        &rust,
        r#"
    let bad = Account { id: 1, balance: 1_000_000, limit: -5 };
    let _ = deposit(bad, 100_000);
"#,
    );
    assert!(
        !param_self_panic.status.success(),
        "expected debug panic on negative limit parameter"
    );
    let stderr = String::from_utf8_lossy(&param_self_panic.stderr);
    assert!(
        stderr.contains("type invariant failed for `Account` on parameter `a`"),
        "unexpected panic message:\n{stderr}"
    );

    // 4. Violating a return Record invariant panics in debug mode.
    let ret_panic = compile_and_run_debug_probe(
        "return_violation",
        &rust,
        r#"
    let ok = Account { id: 1, balance: 1_000_000, limit: 5_000_000 };
    let _ = withdraw(ok, 2_000_000);
"#,
    );
    assert!(
        !ret_panic.status.success(),
        "expected debug panic when returned Account violates invariant"
    );
    let stderr = String::from_utf8_lossy(&ret_panic.stderr);
    assert!(
        stderr.contains("return type invariant failed for `Account`"),
        "unexpected panic message:\n{stderr}"
    );
}

#[test]
fn transpiler_skips_ghost_calling_record_invariants_and_blocks_raw_on_invariant_return() {
    let ghost_inv_source = r#"
        type Boxed = {
            value: Int,
        } invariant {
            is_positive(self.value),
        }

        ghost fn is_positive(n: Int) -> Bool {
            n > 0
        }

        fn identity(b: Boxed) -> Boxed {
            b
        }
    "#;
    let module = parse_module(ghost_inv_source).expect("module should parse");
    let rust = transpile_to_rust(&module).expect("ghost-calling invariant should be erased");
    assert!(
        !rust.contains("is_positive"),
        "ghost-calling invariant clause must be omitted from runtime assertions:\n{rust}"
    );
    assert!(
        !rust.contains("debug_assert!"),
        "no runtime assertion should be emitted when only ghost invariant exists:\n{rust}"
    );

    // Returning a Record with an invariant counts as contracted and must reject Expr::Raw.
    let mut raw_module = module;
    raw_module.functions[1].body = axiom_ast::Expr::Raw("b".into());
    let err = transpile_to_rust(&raw_module)
        .expect_err("Expr::Raw must be forbidden when return type has a Record invariant");
    assert!(
        err.to_string().contains("Expr::Raw is forbidden"),
        "unexpected error: {err}"
    );
}

#[test]
fn transpiler_blocks_unknown_external_callee_on_invariant_return() {
    let source = r#"
        type Positive = {
            value: Int,
        } invariant {
            value > 0,
        }

        fn make_from_external(x: Int) -> Positive {
            external_blackbox(x)
        }
    "#;
    let err = transpile_source_to_rust(source)
        .expect_err("unknown external callee must be forbidden when return type has invariant");
    assert!(
        err.to_string().contains("unknown external callees"),
        "unexpected error: {err}"
    );
}

fn transpile_source_to_rust(source: &str) -> Result<String, axiom_transpiler::TranspileError> {
    axiom_transpiler::transpile_source_to_rust(source)
}
