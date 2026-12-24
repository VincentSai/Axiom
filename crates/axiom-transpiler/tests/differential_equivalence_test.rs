use axiom_ast::{Module, DECIMAL_SCALE};
use axiom_parser::parse_module;
use axiom_smt::{find_z3_executable, verify_function_in_module, SmtResult};
use axiom_transpiler::transpile_to_rust;
use std::collections::HashMap;
use std::fs;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn compile_and_run_probe(name: &str, module_rust: &str, main_body: &str) -> Output {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after Unix epoch")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!(
        "axiom_diff_equiv_probe_{name}_{}_{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir).expect("create temp probe dir");

    let rust_path = temp_dir.join(format!("{name}.rs"));
    let exe_path = temp_dir.join(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    });
    let full_source = format!(
        "#![allow(dead_code, unused_parens)]\n{module_rust}\nfn main() {{\n{main_body}\n}}\n"
    );
    fs::write(&rust_path, &full_source).expect("write probe source");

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
        "rustc --edition=2021 -D warnings -C debug-assertions=yes failed for probe `{name}`:\n\
         --- source ---\n{full_source}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );

    let output = Command::new(&exe_path)
        .output()
        .expect("failed to execute probe binary");

    let _ = fs::remove_dir_all(&temp_dir);
    output
}

fn verify_all_non_ghost_contracted(module: &Module) {
    let has_z3 = find_z3_executable().is_some();
    for func in module.functions.iter().filter(|f| !f.is_ghost) {
        let has_return_invariant = !module
            .expand_record_invariants_for_var("result", &func.return_type)
            .is_empty();
        if !func.has_contracts() && !has_return_invariant {
            continue;
        }
        let result = verify_function_in_module(func, module);
        if has_z3 {
            assert!(
                result.is_proved(),
                "expected Z3 to prove `{}` but got: {result:?}",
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
    }
}

fn ce_i64(ce: &HashMap<String, f64>, key: &str, default: i64) -> i64 {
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

fn ref_dec_mul(a: i64, b: i64) -> i64 {
    (((a as i128) * (b as i128)) / (DECIMAL_SCALE as i128)) as i64
}

fn ref_dec_div(a: i64, b: i64) -> i64 {
    (((a as i128) * (DECIMAL_SCALE as i128)) / (b as i128)) as i64
}

fn ref_dec_mul_int(a: i64, n: i64) -> i64 {
    ((a as i128) * (n as i128)) as i64
}

fn ref_dec_div_int(a: i64, n: i64) -> i64 {
    ((a as i128) / (n as i128)) as i64
}

fn ref_int_div_dec(n: i64, a: i64) -> i64 {
    (((n as i128) * (DECIMAL_SCALE as i128) * (DECIMAL_SCALE as i128)) / (a as i128)) as i64
}

fn ref_nested_match_shadow(x: i64, flag: bool) -> i64 {
    if flag {
        match x {
            0 => {
                let y = 100;
                y + 1
            }
            1 => {
                let y = 200;
                y - 5
            }
            _ => {
                let inner = match x > 0 {
                    true => {
                        let y = x * 2;
                        y + 3
                    }
                    false => {
                        let y = -x;
                        y + 7
                    }
                };
                inner + x
            }
        }
    } else {
        let shifted = x - 10;
        let inner = {
            let shifted = 40;
            shifted + 2
        };
        match shifted {
            0 => inner,
            _ => shifted * 3,
        }
    }
}

#[test]
fn differential_int_and_decimal_arithmetic_matches_compiled_rust() {
    let source = r#"
        type Wallet = {
            id: Int,
            balance: Decimal,
            reserved: Decimal,
        } invariant {
            balance >= 0.0d,
            self.reserved >= 0.0d,
        }

        ghost fn wallet_equity(w: Wallet) -> Decimal {
            w.balance + w.reserved
        }

        fn int_trunc_div(a: Int, b: Int) -> Int
            requires {
                a >= -10000,
                a <= 10000,
                b >= -1000,
                b <= 1000,
                b != 0,
            }
            ensures {
                result >= -10000,
                result <= 10000,
            }
        {
            a / b
        }

        fn int_trunc_mod(a: Int, b: Int) -> Int
            requires {
                a >= -10000,
                a <= 10000,
                b >= -1000,
                b <= 1000,
                b != 0,
            }
            ensures {
                result > -1000,
                result < 1000,
                (a >= 0) => (result >= 0),
                (a <= 0) => (result <= 0),
            }
        {
            a % b
        }

        fn int_negate(a: Int) -> Int
            requires { a >= -1000000, a <= 1000000 }
            ensures { result + a == 0 }
        {
            -a
        }

        fn int_mul_add(a: Int, b: Int, c: Int) -> Int
            requires {
                a >= -1000,
                a <= 1000,
                b >= -1000,
                b <= 1000,
                c >= -10000,
                c <= 10000,
            }
            ensures {
                result == a * b + c,
                result >= -1010000,
                result <= 1010000,
            }
        {
            let prod = a * b;
            prod + c
        }

        fn dec_add(a: Decimal, b: Decimal) -> Decimal
            requires {
                a >= -10000.0d,
                a <= 10000.0d,
                b >= -10000.0d,
                b <= 10000.0d,
            }
            ensures { result == a + b }
        {
            a + b
        }

        fn dec_sub(a: Decimal, b: Decimal) -> Decimal
            requires {
                a >= -10000.0d,
                a <= 10000.0d,
                b >= -10000.0d,
                b <= 10000.0d,
            }
            ensures { result == a - b }
        {
            a - b
        }

        fn dec_mul(a: Decimal, b: Decimal) -> Decimal
            requires {
                a >= -1000.0d,
                a <= 1000.0d,
                b >= -1000.0d,
                b <= 1000.0d,
            }
            ensures { result == a * b }
        {
            a * b
        }

        fn dec_div(a: Decimal, b: Decimal) -> Decimal
            requires {
                a >= -1000.0d,
                a <= 1000.0d,
                b >= -1000.0d,
                b <= 1000.0d,
                b != 0.0d,
            }
            ensures { result == a / b }
        {
            a / b
        }

        fn dec_mul_int(a: Decimal, n: Int) -> Decimal
            requires {
                a >= -10000.0d,
                a <= 10000.0d,
                n >= -100,
                n <= 100,
            }
            ensures { result == a * n }
        {
            a * n
        }

        fn int_mul_dec(n: Int, a: Decimal) -> Decimal
            requires {
                n >= -100,
                n <= 100,
                a >= -10000.0d,
                a <= 10000.0d,
            }
            ensures { result == n * a }
        {
            n * a
        }

        fn dec_div_int(a: Decimal, n: Int) -> Decimal
            requires {
                a >= -10000.0d,
                a <= 10000.0d,
                n >= -100,
                n <= 100,
                n != 0,
            }
            ensures { result == a / n }
        {
            a / n
        }

        fn int_div_dec(n: Int, a: Decimal) -> Decimal
            requires {
                n >= -1000,
                n <= 1000,
                a >= -1000.0d,
                a <= 1000.0d,
                a != 0.0d,
            }
            ensures { result == n / a }
        {
            n / a
        }

        fn nested_match_shadow(x: Int, flag: Bool) -> Int
            requires { x >= -1000, x <= 1000 }
            ensures {
                (flag && x == 0) => (result == 101),
                (flag && x == 1) => (result == 195),
                (!flag && x == 10) => (result == 42),
                result >= -3030,
                result <= 3003,
            }
        {
            match flag {
                true => match x {
                    0 => {
                        let y = 100;
                        y + 1
                    },
                    1 => {
                        let y = 200;
                        y - 5
                    },
                    _ => {
                        let inner = match x > 0 {
                            true => {
                                let y = x * 2;
                                y + 3
                            },
                            false => {
                                let y = -x;
                                y + 7
                            },
                        };
                        inner + x
                    },
                },
                false => {
                    let shifted = x - 10;
                    let inner = {
                        let shifted = 40;
                        shifted + 2
                    };
                    match shifted {
                        0 => inner,
                        _ => shifted * 3,
                    }
                },
            }
        }

        fn transfer_to_reserved(w: Wallet, amount: Decimal) -> Wallet
            requires {
                amount >= 0.0d,
                amount <= w.balance,
                w.balance <= 1000000.0d,
                w.reserved <= 1000000.0d,
                amount <= 1000000.0d,
            }
            ensures {
                result.id == w.id,
                wallet_equity(result) == wallet_equity(w),
            }
        {
            Wallet {
                id: w.id,
                balance: w.balance - amount,
                reserved: w.reserved + amount,
            }
        }
    "#;

    let module = parse_module(source).expect("differential module must parse");
    verify_all_non_ghost_contracted(&module);

    let rust = transpile_to_rust(&module).expect("differential module must transpile");
    assert!(
        !rust.contains("wallet_equity"),
        "ghost function `wallet_equity` must be erased from generated Rust:\n{rust}"
    );

    // Build a deterministic boundary/sign grid and verify every output against exact reference math.
    let int_as: &[i64] = &[-9999, -17, -7, -1, 0, 1, 7, 17, 9999];
    let int_bs: &[i64] = &[-1000, -5, -3, -1, 1, 3, 5, 1000];
    let neg_xs: &[i64] = &[-1_000_000, -42, -1, 0, 1, 42, 1_000_000];
    let mul_add_triples: &[(i64, i64, i64)] = &[
        (-1000, -1000, -10000),
        (-1000, 1000, 10000),
        (1000, -1000, 0),
        (13, -7, 5),
        (0, 999, -123),
        (1000, 1000, 10000),
    ];
    let dec_vals: &[i64] = &[
        -1_000_000_000, // -1000.0d
        -12_345_678,    // -12.345678d
        -1_500_000,     // -1.5d
        -1,             // -0.000001d
        0,              // 0.0d
        1,              // 0.000001d
        500_000,        // 0.5d
        1_500_000,      // 1.5d
        12_345_678,     // 12.345678d
        1_000_000_000,  // 1000.0d
    ];
    let dec_divisors: &[i64] = &[
        -1_000_000_000,
        -2_500_000,
        -500_000,
        -1,
        1,
        500_000,
        2_500_000,
        1_000_000_000,
    ];
    let mixed_ints: &[i64] = &[-100, -3, -1, 0, 1, 3, 100];
    let match_xs: &[i64] = &[-1000, -7, -1, 0, 1, 2, 10, 11, 1000];
    let wallet_cases: &[(i64, i64, i64, i64)] = &[
        (1, 0, 0, 0),
        (2, 1_500_000, 250_000, 1_500_000),
        (3, 10_000_000, 5_000_000, 3_333_333),
        (4, 1, 999_999_999_999, 1),
    ];

    let mut expected_lines: Vec<String> = Vec::new();
    let mut main_body = String::new();

    for &a in int_as {
        for &b in int_bs {
            main_body.push_str(&format!(
                "    println!(\"div({a},{b})={{}}\", int_trunc_div({a}, {b}));\n"
            ));
            expected_lines.push(format!("div({a},{b})={}", a / b));

            main_body.push_str(&format!(
                "    println!(\"mod({a},{b})={{}}\", int_trunc_mod({a}, {b}));\n"
            ));
            expected_lines.push(format!("mod({a},{b})={}", a % b));
        }
    }

    for &x in neg_xs {
        main_body.push_str(&format!(
            "    println!(\"neg({x})={{}}\", int_negate({x}));\n"
        ));
        expected_lines.push(format!("neg({x})={}", -x));
    }

    for &(a, b, c) in mul_add_triples {
        main_body.push_str(&format!(
            "    println!(\"fma({a},{b},{c})={{}}\", int_mul_add({a}, {b}, {c}));\n"
        ));
        expected_lines.push(format!("fma({a},{b},{c})={}", a * b + c));
    }

    for &a in dec_vals {
        for &b in dec_vals {
            main_body.push_str(&format!(
                "    println!(\"dadd({a},{b})={{}}\", dec_add({a}, {b}));\n"
            ));
            expected_lines.push(format!("dadd({a},{b})={}", a + b));

            main_body.push_str(&format!(
                "    println!(\"dsub({a},{b})={{}}\", dec_sub({a}, {b}));\n"
            ));
            expected_lines.push(format!("dsub({a},{b})={}", a - b));

            main_body.push_str(&format!(
                "    println!(\"dmul({a},{b})={{}}\", dec_mul({a}, {b}));\n"
            ));
            expected_lines.push(format!("dmul({a},{b})={}", ref_dec_mul(a, b)));
        }
        for &b in dec_divisors {
            main_body.push_str(&format!(
                "    println!(\"ddiv({a},{b})={{}}\", dec_div({a}, {b}));\n"
            ));
            expected_lines.push(format!("ddiv({a},{b})={}", ref_dec_div(a, b)));
        }
    }

    for &a in dec_vals {
        for &n in mixed_ints {
            main_body.push_str(&format!(
                "    println!(\"dmi({a},{n})={{}}\", dec_mul_int({a}, {n}));\n"
            ));
            expected_lines.push(format!("dmi({a},{n})={}", ref_dec_mul_int(a, n)));

            main_body.push_str(&format!(
                "    println!(\"imd({n},{a})={{}}\", int_mul_dec({n}, {a}));\n"
            ));
            expected_lines.push(format!("imd({n},{a})={}", ref_dec_mul_int(a, n)));

            if n != 0 {
                main_body.push_str(&format!(
                    "    println!(\"ddi({a},{n})={{}}\", dec_div_int({a}, {n}));\n"
                ));
                expected_lines.push(format!("ddi({a},{n})={}", ref_dec_div_int(a, n)));
            }
        }
    }

    for &n in &[-1000_i64, -7, -1, 0, 1, 7, 1000] {
        for &a in dec_divisors {
            main_body.push_str(&format!(
                "    println!(\"idd({n},{a})={{}}\", int_div_dec({n}, {a}));\n"
            ));
            expected_lines.push(format!("idd({n},{a})={}", ref_int_div_dec(n, a)));
        }
    }

    for &x in match_xs {
        for &flag in &[false, true] {
            main_body.push_str(&format!(
                "    println!(\"ms({x},{flag})={{}}\", nested_match_shadow({x}, {flag}));\n"
            ));
            expected_lines.push(format!(
                "ms({x},{flag})={}",
                ref_nested_match_shadow(x, flag)
            ));
        }
    }

    for &(id, balance, reserved, amount) in wallet_cases {
        main_body.push_str(&format!(
            "    {{\n\
                 let w = Wallet {{ id: {id}, balance: {balance}, reserved: {reserved} }};\n\
                 let out = transfer_to_reserved(w, {amount});\n\
                 println!(\"wallet({id},{balance},{reserved},{amount})=({{}},{{}},{{}})\", out.id, out.balance, out.reserved);\n\
             }}\n"
        ));
        expected_lines.push(format!(
            "wallet({id},{balance},{reserved},{amount})=({id},{},{})",
            balance - amount,
            reserved + amount
        ));
    }

    let output = compile_and_run_probe("int_dec_grid", &rust, &main_body);
    assert!(
        output.status.success(),
        "differential probe panicked or failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let actual_lines: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .collect();

    assert_eq!(
        actual_lines.len(),
        expected_lines.len(),
        "line count mismatch between compiled Rust output and reference grid"
    );
    for (idx, (actual, expected)) in actual_lines.iter().zip(expected_lines.iter()).enumerate() {
        assert_eq!(
            actual, expected,
            "differential mismatch at case #{idx}: compiled Rust produced `{actual}`, expected `{expected}`"
        );
    }
}

#[test]
fn differential_z3_counterexamples_trigger_rust_debug_assert_panics() {
    if find_z3_executable().is_none() {
        return;
    }

    let source = r#"
        type Vault = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn buggy_withdraw(balance: Decimal, amount: Decimal) -> Decimal
            requires {
                balance >= 0.0d,
                balance <= 1000.0d,
                amount >= 0.0d,
                amount <= 1000.0d,
            }
            ensures { result >= 0.0d }
        {
            balance - amount
        }

        fn buggy_missing_negative_branch(x: Int) -> Int
            requires { x >= -1000, x <= 1000 }
            ensures { result >= 0 }
        {
            match x > 10 {
                true => x,
                false => x,
            }
        }

        fn buggy_div_no_guard(a: Int, b: Int) -> Int
            requires {
                a >= -1000,
                a <= 1000,
                b >= -100,
                b <= 100,
            }
            ensures {
                result >= -1000,
                result <= 1000,
            }
        {
            a / b
        }

        fn buggy_bounds_add(a: Int, b: Int) -> Int
            requires {
                a >= 0,
                a <= 100,
                b >= 0,
                b <= 100,
            }
            ensures { result <= 100 }
        {
            a + b
        }

        fn buggy_record_withdraw(acc: Vault, amount: Decimal) -> Vault
            requires {
                acc.balance <= 1000.0d,
                amount >= 0.0d,
                amount <= 1000.0d,
            }
        {
            Vault {
                id: acc.id,
                balance: acc.balance - amount,
            }
        }
    "#;

    let module = parse_module(source).expect("buggy module must parse");
    let rust = transpile_to_rust(&module).expect("buggy module must transpile");

    let mut ces: HashMap<&str, HashMap<String, f64>> = HashMap::new();
    for func in &module.functions {
        let res = verify_function_in_module(func, &module);
        match res {
            SmtResult::CounterExample(ce) => {
                ces.insert(func.name.as_str(), ce);
            }
            other => panic!(
                "expected Z3 CounterExample for intentionally buggy `{}`, got: {other:?}",
                func.name
            ),
        }
    }

    let w_ce = &ces["buggy_withdraw"];
    let w_balance = ce_i64(w_ce, "balance", 0);
    let w_amount = ce_i64(w_ce, "amount", 0);

    let neg_ce = &ces["buggy_missing_negative_branch"];
    let neg_x = ce_i64(neg_ce, "x", 0);

    let div_ce = &ces["buggy_div_no_guard"];
    let div_a = ce_i64(div_ce, "a", 0);
    let div_b = ce_i64(div_ce, "b", 0);

    let bounds_ce = &ces["buggy_bounds_add"];
    let bounds_a = ce_i64(bounds_ce, "a", 0);
    let bounds_b = ce_i64(bounds_ce, "b", 0);

    let rec_ce = &ces["buggy_record_withdraw"];
    let rec_id = ce_i64(rec_ce, "acc_id", 0);
    let rec_balance = ce_i64(rec_ce, "acc_balance", 0);
    let rec_amount = ce_i64(rec_ce, "amount", 0);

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

    println!("{{}}", check_panics("buggy_withdraw", || {{
        let _ = buggy_withdraw({w_balance}_i64, {w_amount}_i64);
    }}));
    println!("{{}}", check_panics("buggy_missing_negative_branch", || {{
        let _ = buggy_missing_negative_branch({neg_x}_i64);
    }}));
    println!("{{}}", check_panics("buggy_div_no_guard", || {{
        let _ = buggy_div_no_guard({div_a}_i64, {div_b}_i64);
    }}));
    println!("{{}}", check_panics("buggy_bounds_add", || {{
        let _ = buggy_bounds_add({bounds_a}_i64, {bounds_b}_i64);
    }}));
    println!("{{}}", check_panics("buggy_record_withdraw", || {{
        let acc = Vault {{ id: {rec_id}_i64, balance: {rec_balance}_i64 }};
        let _ = buggy_record_withdraw(acc, {rec_amount}_i64);
    }}));
"#
    );

    let output = compile_and_run_probe("counterexample_panics", &rust, &main_body);
    assert!(
        output.status.success(),
        "counterexample probe runner itself failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let results: HashMap<&str, &str> = stdout
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .collect();

    assert_eq!(results.len(), 5, "expected 5 probe results, got:\n{stdout}");

    for (fn_name, expected_substr) in [
        ("buggy_withdraw", "ensures clause failed"),
        ("buggy_missing_negative_branch", "ensures clause failed"),
        ("buggy_div_no_guard", "attempt to divide by zero"),
        ("buggy_bounds_add", "ensures clause failed"),
        (
            "buggy_record_withdraw",
            "return type invariant failed for `Vault`",
        ),
    ] {
        let status = results.get(fn_name).copied().unwrap_or("<missing>");
        assert!(
            status.starts_with("PANIC:") && status.contains(expected_substr),
            "Z3 counterexample {:?} for `{fn_name}` did not trigger expected panic (`{expected_substr}`): got `{status}`",
            ces[fn_name]
        );
    }
}
