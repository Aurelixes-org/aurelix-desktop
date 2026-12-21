import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const release = args.includes("--release");

function readArg(flag) {
  const idx = args.indexOf(flag);
  return idx >= 0 && idx + 1 < args.length ? args[idx + 1] : null;
}

function hostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const match = out.match(/^host:\s*(\S+)$/m);
  if (!match) throw new Error("Failed to determine rustc host triple");
  return match[1];
}

const explicitTarget =
  readArg("--target") ||
  process.env.TAURI_ENV_TARGET_TRIPLE ||
  process.env.CARGO_BUILD_TARGET ||
  null;
const triple = explicitTarget || hostTriple();
const isWindows = triple.includes("windows");
const exeExt = isWindows ? ".exe" : "";

const cargoArgs = ["build", "-p", "aurelix-helper", "-p", "aurelix-watchdog"];
if (release) cargoArgs.push("--release");
if (explicitTarget) cargoArgs.push("--target", explicitTarget);

console.log(`[prepare-helper] Running: cargo ${cargoArgs.join(" ")}`);
execFileSync("cargo", cargoArgs, { cwd: root, stdio: "inherit" });

const profileDir = release ? "release" : "debug";
const binDir = path.join(root, "src-tauri", "binaries");
fs.mkdirSync(binDir, { recursive: true });
for (const sidecar of ["aurelix-helper", "aurelix-watchdog"]) {
  const parts = explicitTarget ? [explicitTarget, profileDir] : [profileDir];
  const builtPath = path.join(root, "target", ...parts, `${sidecar}${exeExt}`);
  if (!fs.existsSync(builtPath)) throw new Error(`Built ${sidecar} binary not found at ${builtPath}`);
  const destPath = path.join(binDir, `${sidecar}-${triple}${exeExt}`);
  fs.copyFileSync(builtPath, destPath);
  if (!isWindows) fs.chmodSync(destPath, 0o755);
  console.log(`[prepare-helper] Staged ${destPath}`);
}
