## Summary

<!-- Briefly describe what this PR changes and why. -->

Closes #<!-- issue number, if applicable -->

## Verification Checklist

Please review [CONTRIBUTING.md](../CONTRIBUTING.md) and [AGENTS.md](../AGENTS.md) before marking this PR ready:

- [ ] **Contract Lock respected**: No `requires`, `ensures`, or `invariant` clauses were weakened (and no function signatures altered unexpectedly).
- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes.
- [ ] `cargo test --workspace` passes (with Z3 installed).
- [ ] `CURRENT_VERIFICATION_PROFILE` in `crates/axiom-db/src/lib.rs` was updated if SMT encoding semantics changed (or N/A — no SMT semantics change).
- [ ] No untracked, temporary, or unrelated `graphify-out/` files are included in this PR.

## Notes for Reviewers

<!-- Optional: highlight proof strategy, profile bump rationale, or manual test output. -->
