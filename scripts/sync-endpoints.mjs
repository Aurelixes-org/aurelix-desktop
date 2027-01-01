import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const endpointsPath = path.join(root, "config", "endpoints.json");
const tauriConfPath = path.join(root, "src-tauri", "tauri.conf.json");

const checkOnly = process.argv.includes("--check");

const endpoints = JSON.parse(fs.readFileSync(endpointsPath, "utf8"));
const releasesBase = String(endpoints.releasesBaseUrl || "").trim().replace(/\/+$/, "");
if (!releasesBase) {
  console.error("[sync-endpoints] config/endpoints.json is missing releasesBaseUrl");
  process.exit(1);
}

const expectedEndpoint = `${releasesBase}/desktop/latest.json`;
const tauriRaw = fs.readFileSync(tauriConfPath, "utf8");
const tauriConf = JSON.parse(tauriRaw);
const currentEndpoints = tauriConf?.plugins?.updater?.endpoints;
const isSynced =
  Array.isArray(currentEndpoints) &&
  currentEndpoints.length === 1 &&
  currentEndpoints[0] === expectedEndpoint;

if (isSynced) {
  process.exit(0);
}

if (checkOnly) {
  console.error(
    `[sync-endpoints] Drift detected in src-tauri/tauri.conf.json: expected updater endpoint "${expectedEndpoint}", found ${JSON.stringify(currentEndpoints)}. Run "npm run sync:endpoints".`,
  );
  process.exit(1);
}

tauriConf.plugins ??= {};
tauriConf.plugins.updater ??= {};
tauriConf.plugins.updater.endpoints = [expectedEndpoint];
fs.writeFileSync(tauriConfPath, `${JSON.stringify(tauriConf, null, 2)}\n`);
console.log(`[sync-endpoints] Updated src-tauri/tauri.conf.json updater endpoint -> ${expectedEndpoint}`);
