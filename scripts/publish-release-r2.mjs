import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";

const DEFAULT_PUBLIC_BASE = "https://releases.aurelixes.com";
const DEFAULT_PREFIX = "desktop";
const DEFAULT_KEEP = 7;

const UPLOAD_EXTENSIONS = new Set([
  ".deb",
  ".rpm",
  ".AppImage",
  ".exe",
  ".msi",
  ".sig",
]);

function sha256Hex(data) {
  return crypto.createHash("sha256").update(data).digest("hex");
}

function hmac(key, data) {
  return crypto.createHmac("sha256", key).update(data).digest();
}

function encodeRfc3986(str) {
  return encodeURIComponent(str).replace(
    /[!'()*]/g,
    (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

function encodeS3Path(key) {
  return key
    .split("/")
    .map((seg) => encodeRfc3986(seg))
    .join("/");
}

export function parseSemver(tag) {
  const clean = tag.replace(/^v/i, "");
  const match = clean.match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/);
  if (!match) return null;
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    pre: match[4] ?? null,
    raw: tag,
  };
}

export function compareSemverDesc(a, b) {
  const pa = parseSemver(a);
  const pb = parseSemver(b);
  if (!pa && !pb) return b.localeCompare(a);
  if (!pa) return 1;
  if (!pb) return -1;
  if (pa.major !== pb.major) return pb.major - pa.major;
  if (pa.minor !== pb.minor) return pb.minor - pa.minor;
  if (pa.patch !== pb.patch) return pb.patch - pa.patch;
  if (pa.pre === pb.pre) return 0;
  if (pa.pre === null) return -1; // stable > prerelease
  if (pb.pre === null) return 1;
  return pb.pre.localeCompare(pa.pre);
}

export function selectVersionsToPrune(keys, prefix, keep = DEFAULT_KEEP) {
  const versionPrefix = `${prefix.replace(/\/+$/, "")}/`;
  const byVersion = new Map();
  for (const key of keys) {
    if (!key.startsWith(versionPrefix)) continue;
    const rest = key.slice(versionPrefix.length);
    const slash = rest.indexOf("/");
    if (slash <= 0) continue;
    const folder = rest.slice(0, slash);
    if (!parseSemver(folder)) continue;
    if (!byVersion.has(folder)) byVersion.set(folder, []);
    byVersion.get(folder).push(key);
  }
  const sortedVersions = [...byVersion.keys()].sort(compareSemverDesc);
  const keptVersions = sortedVersions.slice(0, keep);
  const prunedVersions = sortedVersions.slice(keep);
  const keysToDelete = prunedVersions.flatMap((v) => byVersion.get(v) ?? []);
  return { keptVersions, prunedVersions, keysToDelete };
}

export function detectUpdaterPlatform(filename) {
  const lower = filename.toLowerCase();
  const isArm = lower.includes("aarch64") || lower.includes("arm64");
  const isX64 =
    lower.includes("x86_64") || lower.includes("amd64") || lower.includes("x64");

  if (lower.endsWith(".appimage")) {
    if (isArm) return "linux-aarch64";
    if (isX64) return "linux-x86_64";
  }
  if (lower.endsWith(".deb") || lower.endsWith(".rpm")) {
    const format = lower.slice(-3);
    if (isArm) return `linux-aarch64-${format}`;
    if (isX64) return `linux-x86_64-${format}`;
  }
  if (lower.endsWith("-setup.exe") || lower.endsWith(".msi")) {
    if (isArm) return "windows-aarch64";
    if (isX64) return "windows-x86_64";
  }
  return null;
}

export function buildLatestManifest({
  version,
  notes,
  pubDate,
  publicBaseUrl,
  prefix,
  files,
}) {
  const cleanVersion = version.replace(/^v/i, "");
  const base = publicBaseUrl.replace(/\/+$/, "");
  const cleanPrefix = prefix.replace(/^\/+|\/+$/g, "");
  const sigByBase = new Map();
  for (const file of files) {
    if (file.name.endsWith(".sig")) {
      sigByBase.set(file.name.slice(0, -4), file.signature.trim());
    }
  }

  const platforms = {};
  for (const file of files) {
    if (file.name.endsWith(".sig")) continue;
    const sig = sigByBase.get(file.name);
    if (!sig) continue;
    const platform = detectUpdaterPlatform(file.name);
    if (!platform) continue;
    const entry = {
      signature: sig,
      url: `${base}/${cleanPrefix}/v${cleanVersion}/${encodeRfc3986(file.name)}`,
      ...(file.sha256 ? { sha256: file.sha256 } : {}),
      ...(Number.isSafeInteger(file.size) && file.size > 0
        ? { size: file.size }
        : {}),
    };
    const isMsi = file.name.toLowerCase().endsWith(".msi");
    if (platform.startsWith("windows-")) {
      platforms[`${platform}-${isMsi ? "msi" : "nsis"}`] = entry;
    }
    // Keep the original OS/arch entries for clients that predate package-specific updates.
    if (!isMsi || !platforms[platform]) platforms[platform] = entry;
  }

  return {
    version: cleanVersion,
    notes: notes || `Aurelix Desktop v${cleanVersion}`,
    pub_date: pubDate || new Date().toISOString(),
    platforms,
  };
}

function validateReleasePlatforms(manifest) {
  for (const arch of ["x86_64", "aarch64"]) {
    for (const target of [`linux-${arch}`, `linux-${arch}-deb`, `linux-${arch}-rpm`, `windows-${arch}-nsis`, `windows-${arch}-msi`]) {
      const entry = manifest.platforms[target];
      if (!entry) throw new Error(`Missing signed updater package for ${target}`);
      if (typeof entry.sha256 !== "string" || !/^[a-f0-9]{64}$/.test(entry.sha256)) {
        throw new Error(`Missing or invalid sha256 for ${target}`);
      }
      if (!Number.isSafeInteger(entry.size) || entry.size <= 0) {
        throw new Error(`Missing or invalid size for ${target}`);
      }
    }
  }
}

class R2Client {
  constructor({ accountId, bucket, accessKeyId, secretAccessKey }) {
    this.host = `${accountId}.r2.cloudflarestorage.com`;
    this.bucket = bucket;
    this.accessKeyId = accessKeyId;
    this.secretAccessKey = secretAccessKey;
    this.region = "auto";
    this.service = "s3";
  }

  async request({ method, pathKey = "", query = {}, body = Buffer.alloc(0), headers = {} }) {
    const now = new Date();
    const amzDate = now.toISOString().replace(/[:-]|\.\d{3}/g, "");
    const dateStamp = amzDate.slice(0, 8);
    const payloadHash = sha256Hex(body);

    const canonicalUri = pathKey
      ? `/${encodeRfc3986(this.bucket)}/${encodeS3Path(pathKey)}`
      : `/${encodeRfc3986(this.bucket)}`;

    const canonicalQuery = Object.keys(query)
      .sort()
      .map((k) => `${encodeRfc3986(k)}=${encodeRfc3986(String(query[k]))}`)
      .join("&");

    const allHeaders = {
      host: this.host,
      "x-amz-content-sha256": payloadHash,
      "x-amz-date": amzDate,
      ...Object.fromEntries(
        Object.entries(headers).map(([k, v]) => [k.toLowerCase(), String(v)]),
      ),
    };

    const sortedKeys = Object.keys(allHeaders).sort();
    const canonicalHeaders = sortedKeys
      .map((k) => `${k}:${allHeaders[k].trim()}\n`)
      .join("");
    const signedHeaders = sortedKeys.join(";");

    const canonicalRequest = [
      method,
      canonicalUri,
      canonicalQuery,
      canonicalHeaders,
      signedHeaders,
      payloadHash,
    ].join("\n");

    const scope = `${dateStamp}/${this.region}/${this.service}/aws4_request`;
    const stringToSign = [
      "AWS4-HMAC-SHA256",
      amzDate,
      scope,
      sha256Hex(canonicalRequest),
    ].join("\n");

    const kDate = hmac(`AWS4${this.secretAccessKey}`, dateStamp);
    const kRegion = hmac(kDate, this.region);
    const kService = hmac(kRegion, this.service);
    const kSigning = hmac(kService, "aws4_request");
    const signature = crypto
      .createHmac("sha256", kSigning)
      .update(stringToSign)
      .digest("hex");

    const authorization = `AWS4-HMAC-SHA256 Credential=${this.accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`;
    const url = `https://${this.host}${canonicalUri}${canonicalQuery ? `?${canonicalQuery}` : ""}`;

    const fetchHeaders = { ...allHeaders, authorization };
    delete fetchHeaders.host;

    const res = await fetch(url, {
      method,
      headers: fetchHeaders,
      body: method === "GET" || method === "HEAD" || method === "DELETE" ? undefined : body,
    });
    const text = await res.text();
    if (!res.ok) {
      throw new Error(`R2 ${method} ${canonicalUri} failed (${res.status}): ${text}`);
    }
    return text;
  }

  async putObject(key, body, contentType, cacheControl) {
    await this.request({
      method: "PUT",
      pathKey: key,
      body,
      headers: {
        "content-type": contentType,
        "cache-control": cacheControl,
      },
    });
  }

  async deleteObject(key) {
    await this.request({ method: "DELETE", pathKey: key });
  }

  async listKeys(prefix) {
    const keys = [];
    let continuationToken = null;
    while (true) {
      const query = { "list-type": "2", prefix };
      if (continuationToken) query["continuation-token"] = continuationToken;
      const xml = await this.request({ method: "GET", query });
      for (const match of xml.matchAll(/<Key>([^<]+)<\/Key>/g)) {
        keys.push(decodeXml(match[1]));
      }
      const next = xml.match(/<NextContinuationToken>([^<]+)<\/NextContinuationToken>/);
      if (!next) break;
      continuationToken = decodeXml(next[1]);
    }
    return keys;
  }
}

function decodeXml(s) {
  return s
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'");
}

function collectFiles(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectFiles(full));
    } else if (entry.isFile()) {
      const ext = entry.name.endsWith(".AppImage")
        ? ".AppImage"
        : path.extname(entry.name);
      if (UPLOAD_EXTENSIONS.has(ext)) {
        const isSig = entry.name.endsWith(".sig");
        const data = fs.readFileSync(full);
        out.push({
          name: entry.name,
          fullPath: full,
          signature: isSig ? data.toString("utf8") : "",
          sha256: isSig ? "" : sha256Hex(data),
          size: isSig ? 0 : data.length,
        });
      }
    }
  }
  return out;
}

function contentTypeFor(filename) {
  if (filename.endsWith(".json")) return "application/json; charset=utf-8";
  if (filename.endsWith(".sig")) return "text/plain; charset=utf-8";
  if (filename.endsWith(".deb")) return "application/vnd.debian.binary-package";
  if (filename.endsWith(".rpm")) return "application/x-rpm";
  if (filename.endsWith(".msi")) return "application/x-msi";
  return "application/octet-stream";
}

function runSelfTest() {
  const versions = Array.from({ length: 12 }, (_, i) => `v0.1.${i}`);
  const keys = [
    "desktop/latest.json",
    ...versions.flatMap((v) => [
      `desktop/${v}/Aurelix_${v.slice(1)}_amd64.deb`,
      `desktop/${v}/Aurelix_${v.slice(1)}_x64-setup.exe`,
    ]),
  ];
  const { keptVersions, prunedVersions, keysToDelete } = selectVersionsToPrune(
    keys,
    "desktop",
    DEFAULT_KEEP,
  );
  assert.equal(keptVersions.length, 7);
  assert.equal(keptVersions[0], "v0.1.11");
  assert.equal(keptVersions[6], "v0.1.5");
  assert.deepEqual(prunedVersions, ["v0.1.4", "v0.1.3", "v0.1.2", "v0.1.1", "v0.1.0"]);
  assert.equal(keysToDelete.length, 10);
  assert.ok(!keysToDelete.includes("desktop/latest.json"));

  const sampleHash = (name) => sha256Hex(Buffer.from(name, "utf8"));
  const mkArtifact = (name, sig, size = 1024) => [
    { name, signature: "", sha256: sampleHash(name), size },
    { name: `${name}.sig`, signature: sig, sha256: "", size: 0 },
  ];
  const manifest = buildLatestManifest({
    version: "v0.2.0",
    notes: "Release notes",
    pubDate: "2026-12-21T00:00:00Z",
    publicBaseUrl: "https://releases.aurelixes.com",
    prefix: "desktop",
    files: [
      ...mkArtifact("Aurelix_0.2.0_amd64.AppImage", "SIG_LINUX_X64\n", 42000000),
      ...mkArtifact("Aurelix_0.2.0_aarch64.AppImage", "SIG_LINUX_ARM64", 41000000),
      ...[
        "Aurelix_0.2.0_amd64.deb",
        "Aurelix_0.2.0_arm64.deb",
        "Aurelix-0.2.0-1.x86_64.rpm",
        "Aurelix-0.2.0-1.aarch64.rpm",
        "Aurelix_0.2.0_x64_en-US.msi",
        "Aurelix_0.2.0_arm64_en-US.msi",
      ].flatMap((name) => mkArtifact(name, `SIG_${name}`, 25000000)),
      ...mkArtifact("Aurelix_0.2.0_x64-setup.exe", "SIG_WIN_X64", 31000000),
      ...mkArtifact("Aurelix_0.2.0_arm64-setup.exe", "SIG_WIN_ARM64", 30000000),
    ],
  });
  assert.equal(manifest.version, "0.2.0");
  assert.equal(
    manifest.platforms["linux-x86_64"].url,
    "https://releases.aurelixes.com/desktop/v0.2.0/Aurelix_0.2.0_amd64.AppImage",
  );
  assert.equal(manifest.platforms["linux-x86_64"].sha256, sampleHash("Aurelix_0.2.0_amd64.AppImage"));
  assert.equal(manifest.platforms["linux-x86_64"].size, 42000000);
  assert.equal(manifest.platforms["linux-aarch64"].signature, "SIG_LINUX_ARM64");
  assert.equal(manifest.platforms["windows-x86_64"].signature, "SIG_WIN_X64");
  assert.equal(manifest.platforms["windows-x86_64"].sha256, sampleHash("Aurelix_0.2.0_x64-setup.exe"));
  assert.equal(manifest.platforms["windows-x86_64"].size, 31000000);
  assert.equal(manifest.platforms["windows-aarch64"].signature, "SIG_WIN_ARM64");
  assert.equal(manifest.platforms["linux-x86_64-deb"].signature, "SIG_Aurelix_0.2.0_amd64.deb");
  assert.match(manifest.platforms["linux-aarch64-rpm"].url, /Aurelix-0\.2\.0-1\.aarch64\.rpm$/);
  assert.match(manifest.platforms["windows-x86_64-msi"].url, /Aurelix_0\.2\.0_x64_en-US\.msi$/);
  assert.equal(manifest.platforms["windows-x86_64-nsis"].signature, "SIG_WIN_X64");
  validateReleasePlatforms(manifest);
  const badSizeManifest = structuredClone(manifest);
  delete badSizeManifest.platforms["windows-x86_64-nsis"].size;
  assert.throws(() => validateReleasePlatforms(badSizeManifest), /Missing or invalid size for windows-x86_64-nsis/);
  const badHashManifest = structuredClone(manifest);
  badHashManifest.platforms["windows-x86_64-msi"].sha256 = "not-a-hash";
  assert.throws(() => validateReleasePlatforms(badHashManifest), /Missing or invalid sha256 for windows-x86_64-msi/);
  delete manifest.platforms["linux-aarch64-deb"];
  assert.throws(() => validateReleasePlatforms(manifest), /Missing signed updater package for linux-aarch64-deb/);
  console.log("[publish-release-r2] Self-test passed.");
}

async function main() {
  const args = process.argv.slice(2);
  if (args.includes("--self-test")) {
    runSelfTest();
    return;
  }

  const readArg = (flag) => {
    const idx = args.indexOf(flag);
    return idx >= 0 && idx + 1 < args.length ? args[idx + 1] : null;
  };

  const version = readArg("--version");
  const artifactsDir = readArg("--artifacts-dir");
  const keep = Number(readArg("--keep") || DEFAULT_KEEP);
  const notes = readArg("--notes") || "";
  if (!version || !artifactsDir) {
    console.error(
      "Usage: node scripts/publish-release-r2.mjs --version v0.1.0 --artifacts-dir ./artifacts [--keep 7]",
    );
    process.exit(1);
  }

  const accountId = process.env.R2_ACCOUNT_ID;
  const bucket = process.env.R2_BUCKET;
  const accessKeyId = process.env.R2_ACCESS_KEY_ID;
  const secretAccessKey = process.env.R2_SECRET_ACCESS_KEY;
  const publicBaseUrl = process.env.R2_PUBLIC_BASE_URL || DEFAULT_PUBLIC_BASE;
  const prefix = process.env.R2_PREFIX || DEFAULT_PREFIX;

  if (!accountId || !bucket || !accessKeyId || !secretAccessKey) {
    throw new Error(
      "Missing required R2 env vars: R2_ACCOUNT_ID, R2_BUCKET, R2_ACCESS_KEY_ID, R2_SECRET_ACCESS_KEY",
    );
  }

  const cleanVersion = version.replace(/^v/i, "");
  const files = collectFiles(artifactsDir);
  if (files.length === 0) {
    throw new Error(`No release artifacts found in ${artifactsDir}`);
  }

  const r2 = new R2Client({ accountId, bucket, accessKeyId, secretAccessKey });
  const versionDir = `${prefix.replace(/^\/+|\/+$/g, "")}/v${cleanVersion}`;
  const manifest = buildLatestManifest({
    version: cleanVersion,
    notes,
    publicBaseUrl,
    prefix,
    files,
  });
  validateReleasePlatforms(manifest);

  for (const file of files) {
    const key = `${versionDir}/${file.name}`;
    const data = fs.readFileSync(file.fullPath);
    console.log(`[publish-r2] Uploading ${key} (${data.length} bytes)`);
    await r2.putObject(
      key,
      data,
      contentTypeFor(file.name),
      "public, max-age=31536000, immutable",
    );
  }

  const latestKey = `${prefix.replace(/^\/+|\/+$/g, "")}/latest.json`;
  const manifestBuf = Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(
    `[publish-r2] Uploading ${latestKey} (platforms: ${Object.keys(manifest.platforms).join(", ")})`,
  );
  await r2.putObject(
    latestKey,
    manifestBuf,
    "application/json; charset=utf-8",
    "no-cache, no-store, must-revalidate",
  );

  const allKeys = await r2.listKeys(`${prefix.replace(/^\/+|\/+$/g, "")}/`);
  const { keptVersions, prunedVersions, keysToDelete } = selectVersionsToPrune(
    allKeys,
    prefix,
    keep,
  );
  console.log(
    `[publish-r2] Retention check (keep=${keep}): keeping [${keptVersions.join(", ")}], pruning [${prunedVersions.join(", ")}]`,
  );
  for (const key of keysToDelete) {
    console.log(`[publish-r2] Deleting old object: ${key}`);
    await r2.deleteObject(key);
  }

  console.log(`[publish-r2] Done publishing v${cleanVersion}.`);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch((err) => {
    console.error("[publish-r2] Failed:", err);
    process.exit(1);
  });
}
