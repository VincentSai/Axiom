// [Axiom Verification Receipt] All formal contracts proved by SMT solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GateStatus {
    Proved,
    Tested,
    Sampled,
    ContractViolation,
    VacuousContract,
    Skipped,
    Unknown,
    TypeError,
    EffectViolation,
    ParseError,
    UnresolvedHole,
}

pub fn verify_status_passes(strict: bool, status: GateStatus, has_contracts: bool) -> bool {
    let result = {
        match status {
            GateStatus::Proved => true,
            GateStatus::Tested => true,
            GateStatus::Sampled => !strict,
            GateStatus::Skipped => !has_contracts,
            GateStatus::ContractViolation => false,
            GateStatus::VacuousContract => false,
            GateStatus::Unknown => false,
            GateStatus::TypeError => false,
            GateStatus::EffectViolation => false,
            GateStatus::ParseError => false,
            GateStatus::UnresolvedHole => false,
        }
    };
    debug_assert!(result == (status == GateStatus::Proved || status == GateStatus::Tested || status == GateStatus::Sampled && !strict || status == GateStatus::Skipped && !has_contracts), "ensures clause failed: result == (status == GateStatus::Proved || status == GateStatus::Tested || status == GateStatus::Sampled && !strict || status == GateStatus::Skipped && !has_contracts)");
    result
}

pub fn emit_gate_allows(unsafe_unverified: bool, has_contracts: bool, is_proved: bool) -> bool {
    let result = { unsafe_unverified || !has_contracts || is_proved };
    debug_assert!(
        result == (unsafe_unverified || !has_contracts || is_proved),
        "ensures clause failed: result == (unsafe_unverified || !has_contracts || is_proved)"
    );
    result
}

pub fn cert_audit_allows(
    integrity_ok: bool,
    profile_matches: bool,
    solver_hash_ok: bool,
    files_match: bool,
    all_proved: bool,
    require_strong: bool,
    all_strong: bool,
) -> bool {
    let result = {
        match !integrity_ok || !profile_matches || !solver_hash_ok || !files_match || !all_proved {
            true => false,
            false => match require_strong {
                true => all_strong,
                false => true,
            },
        }
    };
    debug_assert!(
        result
            == (integrity_ok
                && profile_matches
                && solver_hash_ok
                && files_match
                && all_proved
                && (!require_strong || all_strong)),
        "ensures clause failed: result == (integrity_ok && profile_matches && solver_hash_ok && files_match && all_proved && (!require_strong || all_strong))"
    );
    result
}
