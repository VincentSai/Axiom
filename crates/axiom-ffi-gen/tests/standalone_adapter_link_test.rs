use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use axiom_ffi_gen::{
    generate_c_header, generate_c_header_with_prefix, generate_standalone_c_abi_rust_adapter,
    generate_typescript_bindings, generate_typescript_bindings_with_options, FfiError,
};
use axiom_parser::{load_module_with_imports, parse_module};

const STANDALONE_MODULE_SOURCE: &str = r#"
    effect Ledger {
        fn record_event(code: Int): ()
    }

    type Money = {
        amount: Decimal,
        positive: Bool,
    }

    type Account = {
        id: Int,
        balance: Money,
    }

    type TransferOutcome =
        | Approved(account: Account, fee: Decimal)
        | Declined(code: Int)
        | NoOp

    ghost fn is_positive_money(m: Money) -> Bool {
        m.amount >= 0.0d
    }

    fn apply_credit(account: Account, credit: Decimal) -> TransferOutcome {
        if credit > 0.0d {
            let fee = credit * 0.1d;
            let net = credit - fee;
            let next_money = Money {
                amount: account.balance.amount + net,
                positive: true,
            };
            let next_account = Account {
                id: account.id,
                balance: next_money,
            };
            TransferOutcome.Approved(next_account, fee)
        } else {
            if credit == 0.0d {
                TransferOutcome.NoOp
            } else {
                TransferOutcome.Declined(42)
            }
        }
    }

    fn make_account(id: Int, amount: Decimal) -> Account {
        Account {
            id: id,
            balance: Money {
                amount: amount,
                positive: amount >= 0.0d,
            },
        }
    }

    fn record_audit(code: Int) -> () with [Ledger] {
        Ledger.record_event(code)
    }
"#;

#[test]
fn standalone_adapter_and_prefixed_header_link_and_execute_with_zero_shims() {
    let module = parse_module(STANDALONE_MODULE_SOURCE).expect("source should parse");

    let adapter = generate_standalone_c_abi_rust_adapter(&module)
        .expect("standalone adapter should generate");
    let header = generate_c_header_with_prefix(&module, "AXIOM_STANDALONE_TEST_H", "axiom_")
        .expect("prefixed C header should generate");

    assert!(adapter.contains("mod axiom_core {"));
    assert!(adapter.contains("pub extern \"C\" fn axiom_apply_credit("));
    assert!(adapter.contains("pub extern \"C\" fn axiom_make_account("));
    assert!(adapter.contains("// skipped effectful function `record_audit`"));
    assert!(!adapter.contains("is_positive_money"));

    assert!(header.contains("TransferOutcome axiom_apply_credit(Account account, int64_t credit);"));
    assert!(header.contains("Account axiom_make_account(int64_t id, int64_t amount);"));
    assert!(header.contains("/* skipped effectful function record_audit"));
    assert!(!header.contains("is_positive_money"));

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock valid")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!(
        "axiom-standalone-ffi-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir).expect("temp dir should be created");

    let adapter_path = temp_dir.join("adapter.rs");
    let header_path = temp_dir.join("axiom_standalone.h");
    let harness_path = temp_dir.join("harness.c");
    let exe_path = temp_dir.join(if cfg!(windows) {
        "harness.exe"
    } else {
        "harness"
    });

    fs::write(&adapter_path, &adapter).expect("adapter should be written");
    fs::write(&header_path, &header).expect("header should be written");

    let compile_cdylib = Command::new("rustc")
        .arg("--edition=2021")
        .arg("--crate-type=cdylib")
        .arg("--crate-name=axiom_standalone")
        .arg("-A")
        .arg("warnings")
        .arg(&adapter_path)
        .arg("--out-dir")
        .arg(&temp_dir)
        .output()
        .expect("rustc should run");
    assert!(
        compile_cdylib.status.success(),
        "Failed to compile standalone cdylib:\n{}\nGenerated adapter:\n{adapter}",
        String::from_utf8_lossy(&compile_cdylib.stderr)
    );

    let c_harness = r#"
#include <stdio.h>
#include <stdint.h>
#include <stdbool.h>
#include "axiom_standalone.h"

static int fail(const char *msg, long long got, long long expected) {
    fprintf(stderr, "FAIL: %s (got=%lld, expected=%lld)\n", msg, got, expected);
    return 1;
}

int main(void) {
    Account acc = axiom_make_account(7, 100 * AXIOM_DECIMAL_SCALE);
    if (acc.id != 7) return fail("acc.id", acc.id, 7);
    if (acc.balance.amount != 100000000LL) return fail("acc.balance.amount", acc.balance.amount, 100000000LL);
    if (!acc.balance.positive) return fail("acc.balance.positive", acc.balance.positive, 1);

    /* Credit 10.0d => fee = 1.0d (1_000_000), net = 9.0d (9_000_000), total = 109.0d */
    TransferOutcome approved = axiom_apply_credit(acc, 10 * AXIOM_DECIMAL_SCALE);
    if (approved.tag != TRANSFER_OUTCOME_APPROVED) {
        return fail("approved.tag", approved.tag, TRANSFER_OUTCOME_APPROVED);
    }
    if (approved.payload.Approved.account.id != 7) {
        return fail("approved.account.id", approved.payload.Approved.account.id, 7);
    }
    if (approved.payload.Approved.account.balance.amount != 109000000LL) {
        return fail("approved.account.balance.amount", approved.payload.Approved.account.balance.amount, 109000000LL);
    }
    if (!approved.payload.Approved.account.balance.positive) {
        return fail("approved.account.balance.positive", approved.payload.Approved.account.balance.positive, 1);
    }
    if (approved.payload.Approved.fee != 1000000LL) {
        return fail("approved.fee", approved.payload.Approved.fee, 1000000LL);
    }

    TransferOutcome noop = axiom_apply_credit(acc, 0);
    if (noop.tag != TRANSFER_OUTCOME_NO_OP) {
        return fail("noop.tag", noop.tag, TRANSFER_OUTCOME_NO_OP);
    }

    TransferOutcome declined = axiom_apply_credit(acc, -5 * AXIOM_DECIMAL_SCALE);
    if (declined.tag != TRANSFER_OUTCOME_DECLINED) {
        return fail("declined.tag", declined.tag, TRANSFER_OUTCOME_DECLINED);
    }
    if (declined.payload.Declined.code != 42) {
        return fail("declined.code", declined.payload.Declined.code, 42);
    }

    printf("ZERO_SHIM_C_TO_RUST_SUCCESS\n");
    return 0;
}
"#;
    fs::write(&harness_path, c_harness).expect("C harness should be written");

    let mut gcc_cmd = Command::new("gcc");
    gcc_cmd
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-I")
        .arg(&temp_dir)
        .arg(&harness_path);

    if cfg!(windows) {
        gcc_cmd.arg(temp_dir.join("axiom_standalone.dll"));
    } else {
        gcc_cmd
            .arg("-L")
            .arg(&temp_dir)
            .arg("-laxiom_standalone")
            .arg(format!("-Wl,-rpath,{}", temp_dir.display()));
    }
    let compile_c = gcc_cmd
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("gcc should run");
    assert!(
        compile_c.status.success(),
        "Failed to compile/link C harness with gcc:\n{}\nHeader:\n{header}",
        String::from_utf8_lossy(&compile_c.stderr)
    );

    let lib_env_var = if cfg!(windows) {
        "PATH"
    } else if cfg!(target_os = "macos") {
        "DYLD_LIBRARY_PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut search_paths = vec![temp_dir.clone()];
    if let Some(existing) = std::env::var_os(lib_env_var) {
        search_paths.extend(std::env::split_paths(&existing));
    }
    let joined = std::env::join_paths(search_paths).expect("join lib paths");

    let run_out = Command::new(&exe_path)
        .env(lib_env_var, joined)
        .output()
        .expect("C harness binary should run");
    let stdout = String::from_utf8_lossy(&run_out.stdout);
    let stderr = String::from_utf8_lossy(&run_out.stderr);

    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        run_out.status.success(),
        "C harness failed (code {:?}):\nstdout: {stdout}\nstderr: {stderr}",
        run_out.status.code()
    );
    assert!(stdout.contains("ZERO_SHIM_C_TO_RUST_SUCCESS"));
}

#[test]
fn standalone_adapter_skips_string_and_list_signatures_and_still_compiles() {
    let source = r#"
        type Label = { name: String }
        fn add_ints(a: Int, b: Int) -> Int { a + b }
        fn greet(name: String) -> String { name }
        fn sum_list(xs: List<Int>) -> Int { 0 }
        fn get_label(l: Label) -> Label { l }
    "#;
    let module = parse_module(source).expect("source should parse");
    let adapter =
        generate_standalone_c_abi_rust_adapter(&module).expect("adapter should generate cleanly");

    assert!(adapter.contains("pub extern \"C\" fn axiom_add_ints(a: i64, b: i64) -> i64"));
    assert!(adapter.contains("// skipped FFI type `Label`"));
    assert!(adapter.contains("// skipped pure function `greet`"));
    assert!(adapter.contains("// skipped pure function `sum_list`"));
    assert!(adapter.contains("// skipped pure function `get_label`"));

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock valid")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!(
        "axiom-standalone-skip-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir).expect("temp dir should be created");
    let adapter_path = temp_dir.join("adapter.rs");
    let out_path = temp_dir.join("libadapter.rlib");
    fs::write(&adapter_path, &adapter).expect("adapter should be written");

    let compile = Command::new("rustc")
        .arg("--edition=2021")
        .arg("--crate-type=lib")
        .arg(&adapter_path)
        .arg("-o")
        .arg(&out_path)
        .output()
        .expect("rustc should run");
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        compile.status.success(),
        "adapter with skipped String/List signatures failed to compile:\n{}\n{adapter}",
        String::from_utf8_lossy(&compile.stderr)
    );
}

#[test]
fn c_header_prefix_validation_and_backwards_compatibility() {
    let module = parse_module(STANDALONE_MODULE_SOURCE).expect("source should parse");

    let err = generate_c_header_with_prefix(&module, "VALID_GUARD_H", "bad-prefix-")
        .expect_err("invalid prefix should fail");
    assert_eq!(err, FfiError::InvalidIdentifier("bad-prefix-".into()));

    let unprefixed = generate_c_header(&module, "UNPREFIXED_H").expect("unprefixed header");
    assert!(unprefixed.contains("void record_audit(int64_t code);"));
    assert!(unprefixed.contains("Account make_account(int64_t id, int64_t amount);"));
}

#[test]
fn typescript_bindings_with_bigint_option_for_decimal_and_int() {
    let source = r#"
        type LedgerEntry = {
            id: Int,
            amount: Decimal,
            ratio: Float,
            tags: List<Decimal>,
            note: Option<Int>,
        }
        fn settle(entry: LedgerEntry, delta: Decimal) -> Decimal {
            entry.amount + delta
        }
    "#;
    let module = parse_module(source).expect("source should parse");

    let ts_num = generate_typescript_bindings(&module).expect("default TS bindings");
    assert!(ts_num.contains("export const AXIOM_DECIMAL_SCALE = 1_000_000;"));
    assert!(ts_num.contains("export type AxiomDecimalMicros = number;"));
    assert!(ts_num.contains("readonly id: number;"));
    assert!(ts_num.contains("readonly amount: number;"));
    assert!(ts_num.contains("readonly ratio: number;"));
    assert!(ts_num.contains("readonly tags: ReadonlyArray<number>;"));
    assert!(ts_num.contains("readonly note: number | null;"));
    assert!(ts_num
        .contains("export declare function settle(entry: LedgerEntry, delta: number): number;"));

    let ts_bigint =
        generate_typescript_bindings_with_options(&module, true).expect("bigint TS bindings");
    assert!(ts_bigint.contains("export const AXIOM_DECIMAL_SCALE = 1_000_000n;"));
    assert!(ts_bigint.contains("export type AxiomDecimalMicros = bigint;"));
    assert!(ts_bigint.contains("readonly id: bigint;"));
    assert!(ts_bigint.contains("readonly amount: bigint;"));
    assert!(ts_bigint.contains("readonly ratio: number;"));
    assert!(ts_bigint.contains("readonly tags: ReadonlyArray<bigint>;"));
    assert!(ts_bigint.contains("readonly note: bigint | null;"));
    assert!(ts_bigint
        .contains("export declare function settle(entry: LedgerEntry, delta: bigint): bigint;"));
}

#[test]
fn unit_only_enum_has_4_byte_c_abi_parity_and_exact_field_offsets() {
    let source = r#"
        type EntityKind = | Player | Enemy | Pickup

        type EntitySnapshot = {
            id: Int,
            kind: EntityKind,
            active: Bool,
        }

        fn make_snapshot(id: Int, kind: EntityKind, active: Bool) -> EntitySnapshot {
            EntitySnapshot { id: id, kind: kind, active: active }
        }

        fn is_enemy(snapshot: EntitySnapshot) -> Bool {
            match snapshot.kind {
                EntityKind.Enemy => true,
                _ => false,
            }
        }
    "#;
    let module = parse_module(source).expect("source should parse");

    let adapter = generate_standalone_c_abi_rust_adapter(&module)
        .expect("standalone adapter should generate");
    let header = generate_c_header_with_prefix(&module, "AXIOM_UNIT_ENUM_H", "axiom_")
        .expect("prefixed C header should generate");

    assert!(adapter.contains(
        "#[repr(u32)]\n#[derive(Debug, Clone, Copy, PartialEq, Eq)]\npub enum EntityKind {"
    ));
    assert!(!adapter.contains("EntityKindTag"));
    assert!(!adapter.contains("EntityKindPayload"));
    assert!(!adapter.contains("pub struct EntityKind"));
    assert!(adapter.contains("Self::Player => axiom_core::EntityKind::Player,"));
    assert!(adapter.contains("axiom_core::EntityKind::Enemy => Self::Enemy,"));

    assert!(!header.contains("typedef struct EntityKind EntityKind;"));
    assert!(header.contains("typedef struct EntitySnapshot EntitySnapshot;"));
    assert!(header.contains(
        "typedef enum EntityKind {\n    ENTITY_KIND_PLAYER = 0,\n    ENTITY_KIND_ENEMY = 1,\n    ENTITY_KIND_PICKUP = 2,\n} EntityKind;"
    ));
    assert!(!header.contains("EntityKindTag"));
    assert!(!header.contains("EntityKindPayload"));

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock valid")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!(
        "axiom-unit-enum-ffi-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir).expect("temp dir should be created");

    let adapter_with_layout_probes = format!(
        "{adapter}\n\
         #[no_mangle] pub extern \"C\" fn probe_sizeof_kind() -> usize {{ core::mem::size_of::<EntityKind>() }}\n\
         #[no_mangle] pub extern \"C\" fn probe_sizeof_snapshot() -> usize {{ core::mem::size_of::<EntitySnapshot>() }}\n\
         #[no_mangle] pub extern \"C\" fn probe_offset_id() -> usize {{ core::mem::offset_of!(EntitySnapshot, id) }}\n\
         #[no_mangle] pub extern \"C\" fn probe_offset_kind() -> usize {{ core::mem::offset_of!(EntitySnapshot, kind) }}\n\
         #[no_mangle] pub extern \"C\" fn probe_offset_active() -> usize {{ core::mem::offset_of!(EntitySnapshot, active) }}\n"
    );

    let adapter_path = temp_dir.join("adapter.rs");
    let header_path = temp_dir.join("axiom_unit_enum.h");
    let harness_path = temp_dir.join("harness.c");
    let exe_path = temp_dir.join(if cfg!(windows) {
        "harness.exe"
    } else {
        "harness"
    });

    fs::write(&adapter_path, &adapter_with_layout_probes).expect("adapter should be written");
    fs::write(&header_path, &header).expect("header should be written");

    let compile_cdylib = Command::new("rustc")
        .arg("--edition=2021")
        .arg("--crate-type=cdylib")
        .arg("--crate-name=axiom_unit_enum")
        .arg("-A")
        .arg("warnings")
        .arg(&adapter_path)
        .arg("--out-dir")
        .arg(&temp_dir)
        .output()
        .expect("rustc should run");
    assert!(
        compile_cdylib.status.success(),
        "Failed to compile unit-enum cdylib:\n{}\nGenerated adapter:\n{adapter}",
        String::from_utf8_lossy(&compile_cdylib.stderr)
    );

    let c_harness = r#"
#include <stddef.h>
#include <stdio.h>
#include <stdint.h>
#include <stdbool.h>
#include "axiom_unit_enum.h"

_Static_assert(sizeof(EntityKind) == 4, "EntityKind must be 4 bytes in C ABI");

extern size_t probe_sizeof_kind(void);
extern size_t probe_sizeof_snapshot(void);
extern size_t probe_offset_id(void);
extern size_t probe_offset_kind(void);
extern size_t probe_offset_active(void);

static int fail(const char *msg, size_t got, size_t expected) {
    fprintf(stderr, "FAIL: %s (got=%zu, expected=%zu)\n", msg, got, expected);
    return 1;
}

int main(void) {
    if (probe_sizeof_kind() != 4) return fail("rust sizeof(EntityKind)", probe_sizeof_kind(), 4);
    if (sizeof(EntityKind) != probe_sizeof_kind()) return fail("sizeof(EntityKind) mismatch", sizeof(EntityKind), probe_sizeof_kind());
    if (sizeof(EntitySnapshot) != probe_sizeof_snapshot()) return fail("sizeof(EntitySnapshot) mismatch", sizeof(EntitySnapshot), probe_sizeof_snapshot());
    if (offsetof(EntitySnapshot, id) != probe_offset_id()) return fail("offsetof(id)", offsetof(EntitySnapshot, id), probe_offset_id());
    if (offsetof(EntitySnapshot, kind) != probe_offset_kind()) return fail("offsetof(kind)", offsetof(EntitySnapshot, kind), probe_offset_kind());
    if (offsetof(EntitySnapshot, active) != probe_offset_active()) return fail("offsetof(active)", offsetof(EntitySnapshot, active), probe_offset_active());

    EntitySnapshot enemy = axiom_make_snapshot(99, ENTITY_KIND_ENEMY, true);
    if (enemy.id != 99) return fail("enemy.id", (size_t)enemy.id, 99);
    if (enemy.kind != ENTITY_KIND_ENEMY) return fail("enemy.kind", (size_t)enemy.kind, ENTITY_KIND_ENEMY);
    if (!enemy.active) return fail("enemy.active", (size_t)enemy.active, 1);
    if (!axiom_is_enemy(enemy)) return fail("is_enemy(enemy)", 0, 1);

    EntitySnapshot player = axiom_make_snapshot(1, ENTITY_KIND_PLAYER, true);
    if (player.kind != ENTITY_KIND_PLAYER) return fail("player.kind", (size_t)player.kind, ENTITY_KIND_PLAYER);
    if (axiom_is_enemy(player)) return fail("is_enemy(player)", 1, 0);

    EntitySnapshot pickup = axiom_make_snapshot(2, ENTITY_KIND_PICKUP, false);
    if (pickup.kind != ENTITY_KIND_PICKUP) return fail("pickup.kind", (size_t)pickup.kind, ENTITY_KIND_PICKUP);
    if (axiom_is_enemy(pickup)) return fail("is_enemy(pickup)", 1, 0);

    printf("UNIT_ENUM_4BYTE_ABI_PARITY_SUCCESS\n");
    return 0;
}
"#;
    fs::write(&harness_path, c_harness).expect("C harness should be written");

    let mut gcc_cmd = Command::new("gcc");
    gcc_cmd
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-I")
        .arg(&temp_dir)
        .arg(&harness_path);
    if cfg!(windows) {
        gcc_cmd.arg(temp_dir.join("axiom_unit_enum.dll"));
    } else {
        gcc_cmd
            .arg("-L")
            .arg(&temp_dir)
            .arg("-laxiom_unit_enum")
            .arg(format!("-Wl,-rpath,{}", temp_dir.display()));
    }
    let compile_c = gcc_cmd
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("gcc should run");
    assert!(
        compile_c.status.success(),
        "Failed to compile/link unit-enum C harness with gcc:\n{}\nHeader:\n{header}",
        String::from_utf8_lossy(&compile_c.stderr)
    );

    let lib_env_var = if cfg!(windows) {
        "PATH"
    } else if cfg!(target_os = "macos") {
        "DYLD_LIBRARY_PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut search_paths = vec![temp_dir.clone()];
    if let Some(existing) = std::env::var_os(lib_env_var) {
        search_paths.extend(std::env::split_paths(&existing));
    }
    let joined = std::env::join_paths(search_paths).expect("join lib paths");

    let run_out = Command::new(&exe_path)
        .env(lib_env_var, joined)
        .output()
        .expect("C harness binary should run");
    let stdout = String::from_utf8_lossy(&run_out.stdout);
    let stderr = String::from_utf8_lossy(&run_out.stderr);

    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        run_out.status.success(),
        "unit-enum C harness failed (code {:?}):\nstdout: {stdout}\nstderr: {stderr}",
        run_out.status.code()
    );
    assert!(stdout.contains("UNIT_ENUM_4BYTE_ABI_PARITY_SUCCESS"));
}

#[test]
fn standalone_adapter_fails_closed_when_zero_pure_functions_are_exportable() {
    let option_source = r#"
        fn maybe_inc(x: Int) -> Option<Int> {
            Option.Some(x + 1)
        }
    "#;
    let option_module = parse_module(option_source).expect("option source should parse");
    let option_err = generate_standalone_c_abi_rust_adapter(&option_module)
        .expect_err("Option<Int>-only module should fail closed");
    match option_err {
        FfiError::UnsupportedType(msg) => {
            assert!(
                msg.contains("maybe_inc"),
                "error should name first skipped function: {msg}"
            );
            assert!(
                msg.contains("Option<Int>"),
                "error should name unsupported C-ABI type: {msg}"
            );
        }
        other => panic!("expected FfiError::UnsupportedType, got {other:?}"),
    }

    let list_source = r#"
        fn sum_items(xs: List<Int>) -> Int {
            0
        }
    "#;
    let list_module = parse_module(list_source).expect("list source should parse");
    let list_err = generate_standalone_c_abi_rust_adapter(&list_module)
        .expect_err("List<Int>-only module should fail closed");
    match list_err {
        FfiError::UnsupportedType(msg) => {
            assert!(
                msg.contains("sum_items"),
                "error should name first skipped function: {msg}"
            );
            assert!(
                msg.contains("List<Int>"),
                "error should name unsupported C-ABI type: {msg}"
            );
        }
        other => panic!("expected FfiError::UnsupportedType, got {other:?}"),
    }
}

#[test]
fn namespaced_demo_standalone_adapter_compiles_with_deny_warnings() {
    let entry_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/namespaced_demo/main.ax");
    let (module, _) =
        load_module_with_imports(&entry_path).expect("namespaced_demo should load with imports");

    let adapter = generate_standalone_c_abi_rust_adapter(&module)
        .expect("namespaced_demo standalone adapter should generate");

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock valid")
        .as_nanos();
    let temp_dir = std::env::temp_dir().join(format!(
        "axiom-namespaced-ffi-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&temp_dir).expect("temp dir should be created");

    let adapter_path = temp_dir.join("adapter.rs");
    let out_path = temp_dir.join(if cfg!(windows) {
        "axiom_namespaced_demo.lib"
    } else {
        "libaxiom_namespaced_demo.a"
    });
    fs::write(&adapter_path, &adapter).expect("adapter should be written");

    let compile = Command::new("rustc")
        .arg("--crate-type")
        .arg("staticlib")
        .arg("--edition=2021")
        .arg("-D")
        .arg("warnings")
        .arg(&adapter_path)
        .arg("-o")
        .arg(&out_path)
        .output()
        .expect("rustc should run");
    let stderr = String::from_utf8_lossy(&compile.stderr);
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        compile.status.success(),
        "namespaced_demo rust-adapter failed under -D warnings:\n{stderr}\nGenerated adapter:\n{adapter}"
    );
}
