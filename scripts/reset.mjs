import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";

const dir = path.dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);

if (process.platform === "win32") {
  const psArgs = [
    "-NoProfile",
    "-ExecutionPolicy",
    "Bypass",
    "-File",
    path.join(dir, "reset-windows.ps1"),
    ...args.map((a) => (a === "--keep-helper" ? "-KeepHelper" : a)),
  ];
  const res = spawnSync("powershell.exe", psArgs, { stdio: "inherit" });
  process.exit(res.status ?? 1);
} else if (process.platform === "linux") {
  const res = spawnSync("bash", [path.join(dir, "reset-linux.sh"), ...args], {
    stdio: "inherit",
  });
  process.exit(res.status ?? 1);
} else {
  console.error(
    `[reset] Unsupported platform '${process.platform}'. Run on Linux or Windows.`,
  );
  process.exit(1);
}
