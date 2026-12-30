import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as generated from "../generated/axiom_escrow_wasm.js";
import {
  AXIOM_DECIMAL_SCALE,
  deposit,
  formatMicros,
  refund,
  release,
  serviceFee,
  toMicros,
  type Escrow,
} from "../src/escrow.ts";

function totalFunds(e: Escrow): bigint {
  return e.buyerBalance + e.sellerBalance + e.held;
}

describe("Axiom escrow_ledger.ax compiled via WIT + wasm32-wasip2 + jco", () => {
  it("deposits, releases, and refunds while conserving total funds", () => {
    const initial: Escrow = {
      id: 1n,
      buyerBalance: toMicros(500),
      sellerBalance: toMicros(100),
      held: 0n,
      status: "pending",
    };

    const funded = deposit(initial, toMicros(250));
    assert.equal(funded.id, 1n);
    assert.equal(funded.buyerBalance, toMicros(250));
    assert.equal(funded.sellerBalance, toMicros(100));
    assert.equal(funded.held, toMicros(250));
    assert.equal(funded.status, "funded");
    assert.equal(totalFunds(funded), totalFunds(initial));

    const released = release(funded);
    assert.equal(released.buyerBalance, toMicros(250));
    assert.equal(released.sellerBalance, toMicros(350));
    assert.equal(released.held, 0n);
    assert.equal(released.status, "released");
    assert.equal(totalFunds(released), totalFunds(initial));

    const refunded = refund(funded);
    assert.equal(refunded.buyerBalance, toMicros(500));
    assert.equal(refunded.sellerBalance, toMicros(100));
    assert.equal(refunded.held, 0n);
    assert.equal(refunded.status, "refunded");
    assert.equal(totalFunds(refunded), totalFunds(initial));
  });

  it("computes tiered Decimal service fees with exact i64 micro precision", () => {
    assert.equal(AXIOM_DECIMAL_SCALE, 1_000_000n);
    assert.equal(serviceFee(toMicros(500)), toMicros(2));
    assert.equal(serviceFee(toMicros(999)), toMicros(2));
    assert.equal(serviceFee(toMicros(1000)), toMicros(15));
    assert.equal(serviceFee(toMicros(9999)), toMicros(15));
    assert.equal(serviceFee(toMicros(10000)), toMicros(50));
    assert.equal(formatMicros(serviceFee(toMicros(10000))), "50.000000");
  });

  it("erases ghost specification functions from the Wasm export surface", () => {
    assert.equal("totalFunds" in generated, false);
    assert.equal("total_funds" in generated, false);
  });

  it("traps at runtime when called with violated preconditions", () => {
    const initial: Escrow = {
      id: 42n,
      buyerBalance: toMicros(100),
      sellerBalance: 0n,
      held: 0n,
      status: "pending",
    };

    assert.throws(() => deposit(initial, 0n));
    assert.throws(() => deposit(initial, toMicros(150)));
    assert.throws(() => release(initial));
    assert.throws(() => serviceFee(0n));
  });
});
