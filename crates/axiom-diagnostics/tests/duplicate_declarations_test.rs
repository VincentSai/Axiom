use axiom_diagnostics::{diagnose_source, DiagnosticStatus};

fn assert_duplicate_type_error(source: &str, expected_owner: &str, expected_fragments: &[&str]) {
    let reports = diagnose_source(source);
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status, DiagnosticStatus::TypeError);
    assert_eq!(reports[0].function_name.as_deref(), Some(expected_owner));
    for fragment in expected_fragments {
        assert!(
            reports[0].diagnosis.contains(fragment),
            "expected diagnostic containing `{fragment}`, got: {}",
            reports[0].diagnosis
        );
    }
}

#[test]
fn rejects_duplicate_record_and_enum_type_names() {
    let dup_records = r#"
        type Account = { id: Int }
        type Account = { balance: Decimal }
    "#;
    assert_duplicate_type_error(dup_records, "Account", &["duplicate type", "Account"]);

    let dup_enums = r#"
        type Status = | Open | Closed
        type Status = | Pending
    "#;
    assert_duplicate_type_error(dup_enums, "Status", &["duplicate type", "Status"]);

    let mixed_record_and_enum = r#"
        type Token = { value: Int }
        type Token = | Empty | Full
    "#;
    assert_duplicate_type_error(mixed_record_and_enum, "Token", &["duplicate type", "Token"]);
}

#[test]
fn rejects_duplicate_fields_in_record() {
    let source = r#"
        type Point = {
            x: Int,
            y: Int,
            x: Float,
        }
    "#;
    assert_duplicate_type_error(source, "Point", &["duplicate field", "x", "Point"]);
}

#[test]
fn rejects_duplicate_variants_in_enum() {
    let source = r#"
        type Shape =
            | Circle(radius: Float)
            | Point
            | Circle(diameter: Float)
    "#;
    assert_duplicate_type_error(source, "Shape", &["duplicate variant", "Circle", "Shape"]);
}

#[test]
fn rejects_duplicate_effect_names() {
    let source = r#"
        effect Logger {
            fn log(msg: String): ()
        }
        effect Logger {
            fn warn(msg: String): ()
        }
    "#;
    assert_duplicate_type_error(source, "Logger", &["duplicate effect", "Logger"]);
}

#[test]
fn rejects_duplicate_operation_names_in_effect() {
    let source = r#"
        effect Storage {
            fn read(key: String): String
            fn write(key: String, val: String): ()
            fn read(id: Int): String
        }
    "#;
    assert_duplicate_type_error(
        source,
        "Storage",
        &["duplicate operation", "read", "Storage"],
    );
}

#[test]
fn rejects_duplicate_function_names() {
    let source = r#"
        fn compute(x: Int) -> Int { x + 1 }
        fn compute(y: Int) -> Int { y * 2 }
    "#;
    assert_duplicate_type_error(source, "compute", &["duplicate function", "compute"]);
}

#[test]
fn rejects_duplicate_parameter_names_in_function() {
    let source = r#"
        fn add(x: Int, y: Int, x: Int) -> Int { x + y }
    "#;
    assert_duplicate_type_error(source, "add", &["duplicate parameter", "x", "add"]);
}

#[test]
fn rejects_duplicate_parameter_names_in_effect_operation() {
    let source = r#"
        effect Bank {
            fn transfer(id: Int, id: Int): Bool
        }
    "#;
    assert_duplicate_type_error(
        source,
        "Bank",
        &["duplicate parameter", "id", "Bank.transfer"],
    );
}

#[test]
fn accepts_valid_non_duplicate_module() {
    let source = r#"
        type Point = { x: Int, y: Int }
        type Vector = { x: Int, y: Int }
        type Color = | Red | Green | Blue

        effect Console {
            fn write(msg: String): ()
        }
        effect FileLog {
            fn write(msg: String): ()
        }

        fn inc(x: Int) -> Int { x + 1 }
        fn dec(x: Int) -> Int { x - 1 }
    "#;
    let reports = diagnose_source(source);
    assert!(
        reports
            .iter()
            .all(|report| report.status != DiagnosticStatus::TypeError),
        "expected no TypeError for valid module, got: {reports:?}"
    );
}
