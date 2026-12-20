#!/usr/bin/env node
/**
 * Syncs the Single Source of Truth (SSOT) contract artifacts from the Control
 * monorepo's `@aurelix/contracts` package (Zod v4) into `contracts/`.
 *
 * Canonical source path:
 *   /Users/danielssun/Projects/aurelix/packages/contracts
 *
 * Usage:
 *   node scripts/sync-contracts.mjs [--source <path>] [--build | --no-build] [--check]
 */

import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = dirname(__filename);
const REPO_ROOT = resolve(__dirname, '..');

const DEFAULT_CONTRACTS_DIR = '/Users/danielssun/Projects/aurelix/packages/contracts';
const OUTPUT_DIR = join(REPO_ROOT, 'contracts');

/**
 * Curated client-facing schemas from `@aurelix/contracts`.
 * In addition, any schema whose name matches CLIENT_SCHEMA_PATTERNS
 * (e.g. `client*`, `desktop*`, `device*`, `auth*`, `oauth*`, `hwid*`) is included automatically.
 */
const EXPLICIT_CLIENT_SCHEMAS = new Set([
  'websiteUserIdSchema',
  'accountCredentialsSchema',
  'subscriptionCredentialsSchema',
  'membershipConnectionCodeSchema',
  'membershipSchema',
  'subscriptionClientSchema',
  'subscriptionProtocolSchema',
  'publicPlanSchema',
  'publicPlanSeriesSchema',
  'planCycleSchema',
  'planPriceSchema',
  'planTagSchema',
  'planStatusSchema',
  'descriptionFormatSchema',
  'usageBytesSchema',
  'usageSummarySchema',
  'accountSubscriptionSummarySchema',
  'accountRefundSummarySchema',
]);

const CLIENT_SCHEMA_PATTERNS = [
  /^client[A-Z]/,
  /^desktop[A-Z]/,
  /^device[A-Z]/,
  /^auth[A-Z]/,
  /^oauth[A-Z]/,
  /^hwid[A-Z]/,
];

function parseArgs(argv) {
  const options = {
    source: process.env.AURELIX_CONTRACTS_DIR || DEFAULT_CONTRACTS_DIR,
    build: 'auto', // 'auto' | 'always' | 'never'
    check: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--source' && argv[i + 1]) {
      options.source = resolve(argv[++i]);
    } else if (arg === '--build') {
      options.build = 'always';
    } else if (arg === '--no-build') {
      options.build = 'never';
    } else if (arg === '--check') {
      options.check = true;
    } else if (arg === '-h' || arg === '--help') {
      console.log(`Usage: node scripts/sync-contracts.mjs [options]

Options:
  --source <path>  Path to @aurelix/contracts (default: ${DEFAULT_CONTRACTS_DIR})
  --build          Always run \`npm run build\` in contracts package before export
  --no-build       Skip auto-build even if src/ is newer than dist/
  --check          Verify contracts/ is up to date without writing files (exits 1 if drifted)
  -h, --help       Show this help message
`);
      process.exit(0);
    } else {
      console.error(`Unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  return options;
}

function latestMtimeMs(dirPath) {
  if (!existsSync(dirPath)) return 0;
  let latest = 0;
  for (const entry of readdirSync(dirPath, { withFileTypes: true })) {
    const full = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      latest = Math.max(latest, latestMtimeMs(full));
    } else {
      latest = Math.max(latest, statSync(full).mtimeMs);
    }
  }
  return latest;
}

function getGitInfo(contractsDir) {
  try {
    const commit = execFileSync('git', ['-C', contractsDir, 'rev-parse', 'HEAD'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    const shortCommit = execFileSync('git', ['-C', contractsDir, 'rev-parse', '--short', 'HEAD'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    const dirtyOutput = execFileSync(
      'git',
      ['-C', contractsDir, 'status', '--porcelain', '--', '.'],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }
    ).trim();
    return { commit, shortCommit, dirty: dirtyOutput.length > 0 };
  } catch {
    return { commit: null, shortCommit: null, dirty: null };
  }
}

function isZodSchema(value) {
  return Boolean(value && typeof value === 'object' && ('_zod' in value || '_def' in value));
}

function isClientSchema(name) {
  if (EXPLICIT_CLIENT_SCHEMAS.has(name)) return true;
  return CLIENT_SCHEMA_PATTERNS.some((pattern) => pattern.test(name));
}

function stableJson(obj) {
  return `${JSON.stringify(obj, null, 2)}\n`;
}

function sha256(content) {
  return createHash('sha256').update(content, 'utf8').digest('hex');
}

function writeOrCheck(filePath, nextContent, checkOnly) {
  const existing = existsSync(filePath) ? readFileSync(filePath, 'utf8') : null;
  if (existing === nextContent) {
    return { changed: false };
  }
  if (!checkOnly) {
    mkdirSync(dirname(filePath), { recursive: true });
    writeFileSync(filePath, nextContent, 'utf8');
  }
  return { changed: true };
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const contractsDir = resolve(options.source);
  const pkgJsonPath = join(contractsDir, 'package.json');
  const distIndexPath = join(contractsDir, 'dist', 'index.js');
  const srcDir = join(contractsDir, 'src');

  if (!existsSync(pkgJsonPath)) {
    console.error(`[sync-contracts] Contracts package not found at: ${contractsDir}`);
    process.exit(1);
  }

  const pkg = JSON.parse(readFileSync(pkgJsonPath, 'utf8'));

  const needsBuild =
    options.build === 'always' ||
    (options.build === 'auto' &&
      (!existsSync(distIndexPath) || latestMtimeMs(srcDir) > statSync(distIndexPath).mtimeMs));

  if (needsBuild) {
    console.log(`[sync-contracts] Building ${pkg.name} in ${contractsDir}...`);
    execFileSync('npm', ['run', 'build'], { cwd: contractsDir, stdio: 'inherit' });
  }

  if (!existsSync(distIndexPath)) {
    console.error(`[sync-contracts] Missing built entrypoint: ${distIndexPath}`);
    process.exit(1);
  }

  const requireFromContracts = createRequire(pkgJsonPath);
  const { z } = requireFromContracts('zod');
  const contractsModule = await import(`${pathToFileURL(distIndexPath).href}?t=${Date.now()}`);

  const exportKeys = Object.keys(contractsModule).sort();
  const allSchemas = {};
  const clientSchemas = {};
  const constants = {};
  const failedSchemas = [];

  for (const key of exportKeys) {
    const value = contractsModule[key];
    if (isZodSchema(value)) {
      try {
        const jsonSchema = z.toJSONSchema(value, { unrepresentable: 'any' });
        delete jsonSchema.$schema;
        allSchemas[key] = jsonSchema;
        if (isClientSchema(key)) {
          clientSchemas[key] = jsonSchema;
        }
      } catch (err) {
        failedSchemas.push({ name: key, error: err instanceof Error ? err.message : String(err) });
      }
    } else if (
      Array.isArray(value) &&
      value.every((item) => typeof item === 'string' || typeof item === 'number')
    ) {
      constants[key] = value;
    } else if (typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean') {
      constants[key] = value;
    }
  }

  const allSchemasBundle = {
    $schema: 'https://json-schema.org/draft/2020-12/schema',
    $id: 'https://aurelixes.link/contracts/all-schemas.json',
    title: '@aurelix/contracts (Full Catalog)',
    $defs: allSchemas,
    'x-constants': constants,
  };

  const clientSchemasBundle = {
    $schema: 'https://json-schema.org/draft/2020-12/schema',
    $id: 'https://aurelixes.link/contracts/client-schemas.json',
    title: '@aurelix/contracts (Desktop Client Subset — Windows & Linux)',
    $defs: clientSchemas,
    'x-constants': {
      subscriptionClients: constants.subscriptionClients ?? [],
      subscriptionFormats: constants.subscriptionFormats ?? [],
      subscriptionProtocols: constants.subscriptionProtocols ?? [],
    },
  };

  const allSchemasText = stableJson(allSchemasBundle);
  const clientSchemasText = stableJson(clientSchemasBundle);
  const git = getGitInfo(contractsDir);

  const manifest = {
    schemaVersion: 1,
    source: {
      canonicalPath: DEFAULT_CONTRACTS_DIR,
      packageName: pkg.name,
      packageVersion: pkg.version,
      gitCommit: git.commit,
      gitShortCommit: git.shortCommit,
      gitDirty: git.dirty,
    },
    counts: {
      totalExports: exportKeys.length,
      totalSchemas: Object.keys(allSchemas).length,
      clientSchemas: Object.keys(clientSchemas).length,
      constants: Object.keys(constants).length,
      failedSchemas: failedSchemas.length,
    },
    hashes: {
      schemasSha256: sha256(allSchemasText),
      clientSchemasSha256: sha256(clientSchemasText),
    },
    clientSchemaNames: Object.keys(clientSchemas),
    failedSchemas,
  };

  const manifestText = stableJson(manifest);

  const readmeText = `# Aurelix Contracts SSOT (Generated)

> **DO NOT EDIT MANUALLY.** This directory is generated from the canonical Control contracts package:
> \`${DEFAULT_CONTRACTS_DIR}\`

## Sync Metadata

- **Package**: \`${pkg.name}@${pkg.version}\`
- **Source Commit**: \`${git.shortCommit ?? 'unknown'}\`${git.dirty ? ' (dirty working tree)' : ''}
- **Total Schemas**: ${manifest.counts.totalSchemas}
- **Client Subset Schemas**: ${manifest.counts.clientSchemas}
- **Failed Conversions**: ${manifest.counts.failedSchemas}
- **Client Bundle SHA-256**: \`${manifest.hashes.clientSchemasSha256.slice(0, 16)}…\`

## Files

- \`manifest.json\`: Traceability metadata, counts, and SHA-256 hashes.
- \`client-schemas.json\`: Curated JSON Schema (Draft 2020-12) subset consumed by **Aurelix Desktop (Windows & Linux)** Rust & TypeScript layers.
- \`schemas.json\`: Full JSON Schema catalog exported from \`@aurelix/contracts\`.

## How to Re-sync

\`\`\`bash
./scripts/sync-contracts.sh
# Or verify no drift in CI / before commit:
./scripts/sync-contracts.sh --check
\`\`\`
`;

  const targets = [
    { path: join(OUTPUT_DIR, 'schemas.json'), content: allSchemasText },
    { path: join(OUTPUT_DIR, 'client-schemas.json'), content: clientSchemasText },
    { path: join(OUTPUT_DIR, 'manifest.json'), content: manifestText },
    { path: join(OUTPUT_DIR, 'README.md'), content: readmeText },
  ];

  const changedFiles = [];
  for (const target of targets) {
    const res = writeOrCheck(target.path, target.content, options.check);
    if (res.changed) changedFiles.push(target.path);
  }

  if (options.check) {
    if (changedFiles.length > 0) {
      console.error('[sync-contracts] Drift detected in:');
      for (const f of changedFiles) console.error(`  - ${f}`);
      console.error('Run `./scripts/sync-contracts.sh` to update.');
      process.exit(1);
    }
    console.log('[sync-contracts] Contracts SSOT is up to date.');
    return;
  }

  console.log(
    `[sync-contracts] Synced ${manifest.counts.totalSchemas} schemas (${manifest.counts.clientSchemas} client subset) from ${pkg.name}@${pkg.version} (${git.shortCommit ?? 'no-git'}).`
  );
  if (failedSchemas.length > 0) {
    console.warn(`[sync-contracts] Warning: ${failedSchemas.length} schema(s) failed conversion:`);
    for (const f of failedSchemas) console.warn(`  - ${f.name}: ${f.error}`);
  }
  if (changedFiles.length === 0) {
    console.log('[sync-contracts] No file changes.');
  } else {
    console.log(`[sync-contracts] Updated ${changedFiles.length} file(s) in contracts/.`);
  }
}

main().catch((err) => {
  console.error('[sync-contracts] Fatal error:', err);
  process.exit(1);
});
