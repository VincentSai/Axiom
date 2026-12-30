import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const demoRoot = path.resolve(__dirname, "..");
const repoRoot = path.resolve(demoRoot, "..", "..");
const axiomSource = path.resolve(repoRoot, "examples", "escrow_ledger.ax");
const guestDir = path.join(demoRoot, "wasm-guest");
const guestSrcDir = path.join(guestDir, "src");
const guestWitDir = path.join(guestDir, "wit");
const generatedDir = path.join(demoRoot, "generated");

function findAxiomBin() {
  const candidates = [
    path.join(repoRoot, "target", "release", "axiom.exe"),
    path.join(repoRoot, "target", "debug", "axiom.exe"),
    path.join(repoRoot, "target", "release", "axiom"),
    path.join(repoRoot, "target", "debug", "axiom"),
  ];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  return "axiom";
}

function run(cmd, args, cwd = demoRoot) {
  console.log(`> ${cmd} ${args.join(" ")}`);
  execFileSync(cmd, args, {
    cwd,
    stdio: "inherit",
    shell: process.platform === "win32" && (cmd === "npx" || cmd === "npm"),
  });
}

fs.mkdirSync(guestSrcDir, { recursive: true });
fs.mkdirSync(guestWitDir, { recursive: true });
fs.rmSync(generatedDir, { recursive: true, force: true });

const axiomBin = findAxiomBin();
console.log(`Using Axiom CLI: ${axiomBin}`);

// 1. Fail-closed formal verification + contract mutation strength check.
run(axiomBin, [
  "verify",
  "--strict",
  "--check-contract-strength",
  "--fail-on-weak",
  axiomSource,
]);

// 2. Transpile verified pure Axiom core to Rust.
run(axiomBin, [
  "emit-rust",
  axiomSource,
  "-o",
  path.join(guestSrcDir, "axiom_core.rs"),
]);

// 3. Export WIT interface and wit-bindgen Rust guest glue.
run(axiomBin, [
  "export-wit",
  axiomSource,
  "--package",
  "axiom:escrow-ledger",
  "-o",
  path.join(guestWitDir, "escrow-ledger.wit"),
]);
run(axiomBin, [
  "export-wit",
  axiomSource,
  "--package",
  "axiom:escrow-ledger",
  "--guest-rust",
  "-o",
  path.join(guestSrcDir, "wit_guest.rs"),
]);

// 4. Compile WebAssembly Component targeting wasm32-wasip2.
run("cargo", [
  "build",
  "--manifest-path",
  path.join(guestDir, "Cargo.toml"),
  "--target",
  "wasm32-wasip2",
  "--release",
]);

// 5. Transpile Wasm Component to runnable ESM + TypeScript declarations via jco.
const wasmPath = path.join(
  guestDir,
  "target",
  "wasm32-wasip2",
  "release",
  "axiom_escrow_wasm.wasm",
);
const jcoCli = path.join(
  demoRoot,
  "node_modules",
  "@bytecodealliance",
  "jco",
  "dist",
  "jco.js",
);
run(process.execPath, [jcoCli, "transpile", wasmPath, "-o", generatedDir]);

console.log("\nWasm Component + TypeScript bindings generated in ./generated/");
