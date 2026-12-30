#!/usr/bin/env node
/**
 * Atomic, fail-closed GitHub Pages site stager & multi-channel OTA manifest reconciler.
 *
 * Uses only built-in Node.js modules (`node:fs`, `node:path`, global `fetch`).
 * Guarantees:
 * - Stages allowlisted static site files only (never exposes repo source/scripts/keys).
 * - Preserves and reconciles `updates/{stable,beta,dev}.json` from BOTH live GitHub Pages
 *   AND GitHub Releases metadata (`--releases-json`), picking the highest valid `sequence`
 *   per channel so a skipped pending GitHub Actions concurrency run cannot permanently lose
 *   a published channel manifest.
 * - Fails closed on unexpected HTTP errors (anything other than 200 or 404), symbolic links
 *   in staged site content, or structurally malformed `celestial-ota-v1` envelopes.
 * - Writes everything into `<out-dir>.staging`, scans for forbidden files and symlinks,
 *   and replaces `<out-dir>` only after every validation succeeds (never produces a partial `_site`).
 *
 * IMPORTANT: This script performs structural envelope validation only (JSON shape, format,
 * hex/base64 encoding, channel, sequence, asset target rules, and GitHub Release asset
 * completeness). It does NOT perform cryptographic Ed25519 signature verification; signature
 * verification is enforced by `scripts/ota/sign_manifest.mjs` and the Rust OTA client.
 */

import fs from 'node:fs';
import path from 'node:path';

const CHANNELS = ['stable', 'beta', 'dev'];
const STATIC_ALLOWLIST = [
  'index.html',
  'README.md',
  'PRIVACY_POLICY.md',
  'THIRD_PARTY_NOTICES.md',
  '_config.yml',
];
const FORBIDDEN_EXTS = ['.pem', '.key', '.pfx', '.p12', '.rs', '.dart', '.mjs', '.ps1', '.sh', '.yml', '.yaml', '.toml'];

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i++) {
    const tok = argv[i];
    if (tok.startsWith('--')) {
      const k = tok.slice(2);
      const next = argv[i + 1];
      if (next === undefined || next.startsWith('--')) {
        args[k] = true;
      } else {
        args[k] = next;
        i++;
      }
    }
  }
  return args;
}

// Structural envelope validation only; does NOT verify the Ed25519 signature cryptographically.
function validateEnvelopeText(rawText, expectedChannel, sourceLabel) {
  let env;
  try {
    env = JSON.parse(rawText);
  } catch (e) {
    throw new Error(`Malformed JSON in ${sourceLabel}: ${e.message}`);
  }
  if (!env || typeof env !== 'object') {
    throw new Error(`Invalid envelope object in ${sourceLabel}`);
  }
  if (env.format !== 'celestial-ota-v1') {
    throw new Error(`Unsupported OTA format '${env.format}' in ${sourceLabel}`);
  }
  if (typeof env.key_id !== 'string' || env.key_id.trim().length === 0) {
    throw new Error(`Missing key_id in ${sourceLabel}`);
  }
  if (typeof env.signature_hex !== 'string' || !/^[0-9a-fA-F]{128}$/.test(env.signature_hex.trim())) {
    throw new Error(`Invalid Ed25519 signature_hex in ${sourceLabel}`);
  }
  if (typeof env.manifest_canonical_b64 !== 'string' || env.manifest_canonical_b64.trim().length === 0) {
    throw new Error(`Missing manifest_canonical_b64 in ${sourceLabel}`);
  }

  let manifest;
  try {
    const decoded = Buffer.from(env.manifest_canonical_b64.trim(), 'base64').toString('utf8');
    manifest = JSON.parse(decoded);
  } catch (e) {
    throw new Error(`Invalid base64/JSON manifest payload in ${sourceLabel}: ${e.message}`);
  }
  if (!manifest || manifest.schema_version !== 1) {
    throw new Error(`Unsupported schema_version in ${sourceLabel}`);
  }
  if (manifest.channel !== expectedChannel) {
    throw new Error(`Channel mismatch in ${sourceLabel} (expected '${expectedChannel}', got '${manifest.channel}')`);
  }
  if (!Number.isInteger(manifest.sequence) || manifest.sequence < 1) {
    throw new Error(`Invalid sequence (${manifest.sequence}) in ${sourceLabel}`);
  }
  if (typeof manifest.version !== 'string' || manifest.version.trim().length === 0) {
    throw new Error(`Missing version in ${sourceLabel}`);
  }
  if (!Array.isArray(manifest.assets) || manifest.assets.length === 0) {
    throw new Error(`Manifest in ${sourceLabel} must declare at least one release asset`);
  }
  const seenNames = new Set();
  const seenTargets = new Set();
  for (const asset of manifest.assets) {
    if (!asset || typeof asset !== 'object') {
      throw new Error(`Invalid asset entry in ${sourceLabel}`);
    }
    if (typeof asset.file_name !== 'string' || asset.file_name.trim().length === 0) {
      throw new Error(`Asset missing file_name in ${sourceLabel}`);
    }
    if (typeof asset.url !== 'string' || !/^https:\/\//i.test(asset.url.trim())) {
      throw new Error(`Asset '${asset.file_name}' in ${sourceLabel} must use HTTPS URL`);
    }
    if (!Number.isInteger(asset.size_bytes) || asset.size_bytes <= 0) {
      throw new Error(`Asset '${asset.file_name}' in ${sourceLabel} has invalid size_bytes (${asset.size_bytes})`);
    }
    if (typeof asset.sha256 !== 'string' || !/^[0-9a-fA-F]{64}$/.test(asset.sha256.trim())) {
      throw new Error(`Asset '${asset.file_name}' in ${sourceLabel} has invalid sha256`);
    }
    const assetOs = String(asset.os || '').toLowerCase();
    const assetArch = String(asset.arch || '').toLowerCase();
    const assetKind = String(asset.package_kind || '').toLowerCase();
    const supported =
      (assetArch === 'x64' || assetArch === 'arm64') &&
      ((assetOs === 'windows' && assetKind === 'inno_installer') ||
        (assetOs === 'linux' && ['appimage', 'deb', 'rpm'].includes(assetKind)));
    if (!supported) {
      throw new Error(
        `Unsupported OTA target '${assetOs}/${assetArch}/${assetKind}' for asset '${asset.file_name}' in ${sourceLabel}; only Windows and Linux targets are allowed.`,
      );
    }
    const targetKey = `${assetOs}/${assetArch}/${assetKind}`;
    if (seenNames.has(asset.file_name) || seenTargets.has(targetKey)) {
      throw new Error(`Duplicate asset '${asset.file_name}' (${targetKey}) in ${sourceLabel}`);
    }
    seenNames.add(asset.file_name);
    seenTargets.add(targetKey);
  }

  return {
    rawText: `${JSON.stringify(env, null, 2)}\n`,
    sequence: manifest.sequence,
    version: manifest.version,
    assets: manifest.assets,
    sourceLabel,
  };
}

function buildReleaseAssetIndex(releasesJsonPath) {
  if (!releasesJsonPath || !fs.existsSync(releasesJsonPath)) return null;
  const raw = fs.readFileSync(releasesJsonPath, 'utf8');
  const releases = JSON.parse(raw);
  if (!Array.isArray(releases)) {
    throw new Error(`Expected JSON array in --releases-json (${releasesJsonPath})`);
  }
  const byUrl = new Map();
  for (const rel of releases) {
    if (!rel || rel.draft) continue;
    const assets = Array.isArray(rel.assets) ? rel.assets : [];
    for (const a of assets) {
      if (a && typeof a.browser_download_url === 'string') {
        byUrl.set(a.browser_download_url, {
          name: a.name,
          size: Number(a.size),
          state: a.state || 'uploaded',
        });
      }
    }
  }
  return { releases, byUrl };
}

function verifyManifestAssetsPublished(entry, releaseIndex) {
  if (!releaseIndex) return;
  for (const asset of entry.assets) {
    const isGitHubReleaseAsset = /^https:\/\/github\.com\/[^/]+\/[^/]+\/releases\/download\//i.test(
      asset.url,
    );
    if (!isGitHubReleaseAsset) continue;
    const found = releaseIndex.byUrl.get(asset.url);
    if (!found) {
      throw new Error(
        `Partial release rejected: asset '${asset.file_name}' referenced by ${entry.sourceLabel} is missing from published GitHub Releases.`,
      );
    }
    if (found.state && found.state !== 'uploaded') {
      throw new Error(
        `Partial release rejected: asset '${asset.file_name}' has incomplete upload state '${found.state}'.`,
      );
    }
    if (Number.isFinite(found.size) && found.size !== asset.size_bytes) {
      throw new Error(
        `Partial release rejected: asset '${asset.file_name}' size mismatch (manifest=${asset.size_bytes}, release=${found.size}).`,
      );
    }
  }
}

async function fetchManifestOrNull(url, expectedChannel) {
  let resp;
  try {
    resp = await fetch(url, {
      redirect: 'follow',
      headers: { Accept: 'application/json' },
    });
  } catch (e) {
    throw new Error(`Network error fetching ${url}: ${e.message}`);
  }
  if (resp.status === 404) {
    return null;
  }
  if (resp.status !== 200) {
    throw new Error(`Unexpected HTTP ${resp.status} fetching ${url}. Failing closed to preserve OTA site.`);
  }
  const body = await resp.text();
  return validateEnvelopeText(body, expectedChannel, url);
}

function findLatestReleaseAssetUrl(releaseIndex, channel) {
  if (!releaseIndex) return null;
  const targetName = `${channel}.json`;
  const candidates = [];
  for (const rel of releaseIndex.releases) {
    if (!rel || rel.draft) continue;
    const assets = Array.isArray(rel.assets) ? rel.assets : [];
    const hit = assets.find((a) => a && a.name === targetName && typeof a.browser_download_url === 'string');
    if (hit) {
      candidates.push({
        url: hit.browser_download_url,
        publishedMs: Date.parse(rel.published_at || rel.created_at || '') || 0,
      });
    }
  }
  candidates.sort((a, b) => b.publishedMs - a.publishedMs);
  return candidates.length > 0 ? candidates[0].url : null;
}

function lstatOrNull(targetPath) {
  try {
    return fs.lstatSync(targetPath);
  } catch (e) {
    if (e && e.code === 'ENOENT') return null;
    throw e;
  }
}

function scanForForbiddenFiles(dir, rootDir = dir) {
  const dirStat = fs.lstatSync(dir);
  if (dirStat.isSymbolicLink()) {
    const rel = path.relative(rootDir, dir).replace(/\\/g, '/') || path.basename(dir);
    throw new Error(`Symbolic link rejected in staged Pages site: ${rel}`);
  }
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    const rel = path.relative(rootDir, full).replace(/\\/g, '/');
    const lstat = fs.lstatSync(full);
    if (lstat.isSymbolicLink() || entry.isSymbolicLink()) {
      throw new Error(`Symbolic link rejected in staged Pages site: ${rel}`);
    }
    if (lstat.isDirectory()) {
      if (['rust', 'celestial_mail', 'scripts', '.github', '.git', 'packaging'].includes(entry.name)) {
        throw new Error(`Forbidden repository directory staged for Pages: ${rel}`);
      }
      scanForForbiddenFiles(full, rootDir);
    } else if (lstat.isFile()) {
      const lower = entry.name.toLowerCase();
      // `_config.yml` at site root is explicitly allowlisted for GitHub Pages configuration.
      if (rel === '_config.yml') {
        continue;
      }
      if (FORBIDDEN_EXTS.some((ext) => lower.endsWith(ext))) {
        throw new Error(`Forbidden file type staged for Pages: ${rel}`);
      }
    } else {
      throw new Error(`Unsupported special file staged for Pages: ${rel}`);
    }
  }
}

function copyDirRecursive(src, dst, rootSrc = src) {
  const srcStat = fs.lstatSync(src);
  if (srcStat.isSymbolicLink()) {
    const rel = path.relative(rootSrc, src).replace(/\\/g, '/') || path.basename(src);
    throw new Error(`Symbolic link rejected in staged site content: ${rel}`);
  }
  if (!srcStat.isDirectory()) {
    throw new Error(`Expected directory while copying staged site content: ${src}`);
  }
  fs.mkdirSync(dst, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const s = path.join(src, entry.name);
    const d = path.join(dst, entry.name);
    const lstat = fs.lstatSync(s);
    if (lstat.isSymbolicLink() || entry.isSymbolicLink()) {
      const rel = path.relative(rootSrc, s).replace(/\\/g, '/') || entry.name;
      throw new Error(`Symbolic link rejected in staged site content: ${rel}`);
    }
    if (lstat.isDirectory()) {
      copyDirRecursive(s, d, rootSrc);
    } else if (lstat.isFile()) {
      fs.copyFileSync(s, d);
    } else {
      const rel = path.relative(rootSrc, s).replace(/\\/g, '/') || entry.name;
      throw new Error(`Unsupported special file rejected in staged site content: ${rel}`);
    }
  }
}

function pickHigher(current, candidate) {
  if (!candidate) return current;
  if (!current) return candidate;
  if (candidate.sequence > current.sequence) return candidate;
  return current;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const outDir = path.resolve(String(args['out-dir'] || '_site'));
  const repoRoot = path.resolve(String(args['repo-root'] || '.'));
  const pagesBaseUrl = String(
    args['pages-base-url'] || 'https://celestial-code-co.github.io/Celestial-Mail/updates',
  ).replace(/\/+$/, '');
  const overrideChannel = args.channel ? String(args.channel).toLowerCase() : null;
  const overrideManifestPath = args.manifest ? path.resolve(String(args.manifest)) : null;
  const releasesJsonPath = args['releases-json'] ? path.resolve(String(args['releases-json'])) : null;
  const preserveExistingSite = Boolean(args['preserve-existing-site']);

  if (overrideChannel && !CHANNELS.includes(overrideChannel)) {
    throw new Error(`Invalid --channel '${overrideChannel}'.`);
  }
  if (overrideChannel && (!overrideManifestPath || !fs.existsSync(overrideManifestPath))) {
    throw new Error('--manifest path is required and must exist when --channel is set.');
  }

  const outDirStat = lstatOrNull(outDir);
  if (outDirStat && outDirStat.isSymbolicLink()) {
    throw new Error(`Symbolic link rejected as output directory: ${outDir}`);
  }
  const stagingDir = `${outDir}.staging`;
  fs.rmSync(stagingDir, { recursive: true, force: true });
  fs.mkdirSync(path.join(stagingDir, 'updates'), { recursive: true });

  if (preserveExistingSite && outDirStat) {
    if (!outDirStat.isDirectory()) {
      throw new Error(`Existing output path is not a directory: ${outDir}`);
    }
    copyDirRecursive(outDir, stagingDir);
    fs.mkdirSync(path.join(stagingDir, 'updates'), { recursive: true });
  } else {
    for (const fileName of STATIC_ALLOWLIST) {
      const src = path.join(repoRoot, fileName);
      const srcStat = lstatOrNull(src);
      if (!srcStat) continue;
      if (srcStat.isSymbolicLink()) {
        throw new Error(`Symbolic link rejected in staged site content: ${fileName}`);
      }
      if (srcStat.isFile()) {
        fs.copyFileSync(src, path.join(stagingDir, fileName));
      }
    }
    const wellKnown = path.join(repoRoot, '.well-known');
    const wkStat = lstatOrNull(wellKnown);
    if (wkStat) {
      if (wkStat.isSymbolicLink()) {
        throw new Error('Symbolic link rejected in staged site content: .well-known');
      }
      if (wkStat.isDirectory()) {
        copyDirRecursive(wellKnown, path.join(stagingDir, '.well-known'), repoRoot);
      }
    }
  }

  const releaseIndex = buildReleaseAssetIndex(releasesJsonPath);

  // Reconcile every channel independently from live Pages + durable GitHub Releases + optional new manifest.
  for (const ch of CHANNELS) {
    let best = await fetchManifestOrNull(`${pagesBaseUrl}/${ch}.json`, ch);

    const releaseUrl = findLatestReleaseAssetUrl(releaseIndex, ch);
    if (releaseUrl) {
      const relManifest = await fetchManifestOrNull(releaseUrl, ch);
      if (relManifest) {
        verifyManifestAssetsPublished(relManifest, releaseIndex);
      }
      best = pickHigher(best, relManifest);
    }

    // Fallback seed from committed repo `updates/{ch}.json` only if neither live nor release exists.
    const repoManifestPath = path.join(repoRoot, 'updates', `${ch}.json`);
    const repoManifestStat = lstatOrNull(repoManifestPath);
    if (repoManifestStat && repoManifestStat.isSymbolicLink()) {
      throw new Error(`Symbolic link rejected in staged site content: updates/${ch}.json`);
    }
    if (!best && repoManifestStat && ch !== overrideChannel) {
      const repoRaw = fs.readFileSync(repoManifestPath, 'utf8');
      best = validateEnvelopeText(repoRaw, ch, repoManifestPath);
    }

    if (ch === overrideChannel && overrideManifestPath) {
      const overrideStat = lstatOrNull(overrideManifestPath);
      if (overrideStat && overrideStat.isSymbolicLink()) {
        throw new Error(`Symbolic link rejected for --manifest: ${overrideManifestPath}`);
      }
      const newRaw = fs.readFileSync(overrideManifestPath, 'utf8');
      const incoming = validateEnvelopeText(newRaw, ch, overrideManifestPath);
      verifyManifestAssetsPublished(incoming, releaseIndex);
      if (best && incoming.sequence < best.sequence) {
        throw new Error(
          `Refusing to overwrite newer ${ch} manifest (live/release seq=${best.sequence}, incoming seq=${incoming.sequence}).`,
        );
      }
      best = incoming;
    }

    if (best) {
      fs.writeFileSync(path.join(stagingDir, 'updates', `${ch}.json`), best.rawText, 'utf8');
      console.log(`Staged updates/${ch}.json (v${best.version}, seq=${best.sequence}, from=${best.sourceLabel})`);
    } else {
      console.log(`Channel ${ch} has no published manifest yet (HTTP 404); skipped.`);
    }
  }

  // Verify no repository source files, scripts, or key material slipped into staging.
  scanForForbiddenFiles(stagingDir);

  // Atomically replace target outDir only after all checks succeeded.
  const backupDir = `${outDir}.prev`;
  fs.rmSync(backupDir, { recursive: true, force: true });
  if (fs.existsSync(outDir)) {
    fs.renameSync(outDir, backupDir);
  }
  try {
    fs.renameSync(stagingDir, outDir);
    fs.rmSync(backupDir, { recursive: true, force: true });
  } catch (e) {
    if (fs.existsSync(backupDir) && !fs.existsSync(outDir)) {
      fs.renameSync(backupDir, outDir);
    }
    throw e;
  }
  console.log(`Validated and staged Pages site atomically at ${outDir}`);
}

main().catch((err) => {
  console.error(`::error::${err.message}`);
  fs.rmSync(`${path.resolve(String(parseArgs(process.argv.slice(2))['out-dir'] || '_site'))}.staging`, {
    recursive: true,
    force: true,
  });
  process.exit(1);
});
