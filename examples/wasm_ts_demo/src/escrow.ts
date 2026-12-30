export type { Escrow, EscrowStatus, Decimal } from "../generated/axiom_escrow_wasm.js";
export { deposit, release, refund, serviceFee } from "../generated/axiom_escrow_wasm.js";

/** Fixed-point scale used by Axiom `Decimal` (`i64` micros). */
export const AXIOM_DECIMAL_SCALE = 1_000_000n;

/** Convert a whole integer unit amount into Axiom `Decimal` micros. */
export function toMicros(whole: number | bigint): bigint {
  return BigInt(whole) * AXIOM_DECIMAL_SCALE;
}

/** Format Axiom `Decimal` micros as a fixed 2-decimal display string (for demo output). */
export function formatMicros(micros: bigint): string {
  const negative = micros < 0n;
  const abs = negative ? -micros : micros;
  const whole = abs / AXIOM_DECIMAL_SCALE;
  const frac = (abs % AXIOM_DECIMAL_SCALE).toString().padStart(6, "0");
  return `${negative ? "-" : ""}${whole}.${frac}`;
}
