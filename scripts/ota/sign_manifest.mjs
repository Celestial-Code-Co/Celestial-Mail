#!/usr/bin/env node
/**
 * Zero-dependency Ed25519 OTA manifest generator & signer for Celestial Mail.
 * Uses only Node.js built-in modules (`node:crypto`, `node:fs`, `node:path`).
 *
 * Commands:
 *   node scripts/ota/sign_manifest.mjs keygen --out-dir <dir>
 *     Generates a fresh Ed25519 keypair into <dir> (never prints private key to stdout):
 *       - private key PEM (for GitHub Actions Secret `OTA_ED25519_PRIVATE_KEY_PEM`)
 *       - raw 32-byte public key hex (for Repo Variable `OTA_PUBLIC_KEY_HEX` / `CELESTIAL_UPDATE_PUBKEY_HEX`)
 *
 *   node scripts/ota/sign_manifest.mjs validate-keypair \
 *     --key-id <id> \
 *     --public-key-hex <64-hex> \
 *     [--rotation-public-key-hex <64-hex>] \
 *     [--rotation-key-id <id>] \
 *     [--revoked-key-ids <csv>] \
 *     [--public-only] \
 *     [--private-key-file <path>]
 *
 *   node scripts/ota/sign_manifest.mjs sign \
 *     --channel <stable|beta|dev> \
 *     --version <semver> \
 *     --build <uint> \
 *     --engine-version <semver> \
 *     --sequence <uint> \
 *     --key-id <id> \
 *     --base-url <https://github.com/OWNER/REPO/releases/download/TAG> \
 *     [--allow-insecure-loopback] \
 *     --assets-dir <dir> \
 *     --out <updates/stable.json> \
 *     [--expected-public-key-hex <64-hex>] \
 *     [--rotation-public-key-hex <64-hex>] \
 *     [--rotation-key-id <id>] \
 *     [--revoked-key-ids <csv>] \
 *     [--require-key-match] \
 *     [--notes <text>] \
 *     [--notes-file <path>] \
 *     [--expires-days <90>] \
 *     [--critical] \
 *     [--checksums-out <SHA256SUMS.txt>]
 *
 * Private key is read from env `OTA_ED25519_PRIVATE_KEY_PEM` (preferred in CI)
 * or `--private-key-file <path>` (local testing only; never commit private keys!).
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

function parseArgs(argv) {
  const args = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const token = argv[i];
    if (token.startsWith('--')) {
      const key = token.slice(2);
      const next = argv[i + 1];
      if (next === undefined || next.startsWith('--')) {
        args[key] = true;
      } else {
        args[key] = next;
        i++;
      }
    } else {
      args._.push(token);
    }
  }
  return args;
}

// RFC 8410 Ed25519 SubjectPublicKeyInfo DER prefix (12 bytes + 32-byte raw key = 44 bytes).
const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');
// Compressed Edwards curve identity point (weak small-order key rejected by Rust verifier).
const ED25519_IDENTITY_KEY = Buffer.from('0100000000000000000000000000000000000000000000000000000000000000', 'hex');

function rawEd25519PublicKeyBytes(publicKeyObj) {
  if (!publicKeyObj || publicKeyObj.asymmetricKeyType !== 'ed25519') {
    throw new Error(`Expected an Ed25519 key, got '${publicKeyObj?.asymmetricKeyType || 'unknown'}'.`);
  }
  const spki = publicKeyObj.export({ type: 'spki', format: 'der' });
  if (spki.length !== 44 || !spki.subarray(0, 12).equals(ED25519_SPKI_PREFIX)) {
    throw new Error('Unexpected Ed25519 SPKI DER structure.');
  }
  return spki.subarray(12);
}

function rawEd25519PublicKeyHex(publicKeyObj) {
  return rawEd25519PublicKeyBytes(publicKeyObj).toString('hex');
}

function parsePublicKeyHex(rawHex, label) {
  const trimmed = String(rawHex ?? '').trim().toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(trimmed)) {
    throw new Error(`Invalid ${label}: expected exactly 64 hex characters (32 raw Ed25519 bytes).`);
  }
  const raw = Buffer.from(trimmed, 'hex');
  if (raw.equals(ED25519_IDENTITY_KEY)) {
    throw new Error(`Rejected weak small-order Ed25519 identity key for ${label}.`);
  }
  // Confirm the raw bytes represent a valid Ed25519 SubjectPublicKeyInfo key in OpenSSL/Node.
  try {
    const spki = Buffer.concat([ED25519_SPKI_PREFIX, raw]);
    const pub = crypto.createPublicKey({ key: spki, format: 'der', type: 'spki' });
    if (pub.asymmetricKeyType !== 'ed25519') {
      throw new Error('not ed25519');
    }
  } catch (e) {
    throw new Error(`Malformed Ed25519 public key encoding for ${label}: ${e.message}`);
  }
  return raw;
}

function parseRevokedKeyIds(raw) {
  const out = [];
  for (const part of String(raw ?? '').split(',')) {
    const id = part.trim();
    if (id && !out.includes(id)) {
      out.push(id);
    }
  }
  return out;
}

function validateKeyConfig({
  privateKey,
  publicHex,
  keyId,
  rotationPublicHex,
  rotationKeyId,
  revokedKeyIdsRaw,
  requirePrivateMatch,
}) {
  const cleanKeyId = String(keyId ?? '').trim();
  if (!cleanKeyId) {
    throw new Error('Missing or empty signing key_id (OTA_KEY_ID).');
  }
  const revoked = parseRevokedKeyIds(revokedKeyIdsRaw);
  if (revoked.includes(cleanKeyId)) {
    throw new Error(
      `Active signing key_id '${cleanKeyId}' is listed in OTA_REVOKED_KEY_IDS. Assign a distinct replacement OTA_KEY_ID before releasing.`,
    );
  }

  const trimmedPub = String(publicHex ?? '').trim();
  const expectedPubBytes = trimmedPub ? parsePublicKeyHex(trimmedPub, 'OTA_PUBLIC_KEY_HEX') : null;
  if (requirePrivateMatch && !expectedPubBytes) {
    throw new Error('OTA_PUBLIC_KEY_HEX is required to validate signing key consistency.');
  }

  const trimmedRot = String(rotationPublicHex ?? '').trim();
  if (trimmedRot) {
    const rotBytes = parsePublicKeyHex(trimmedRot, 'OTA_ROTATION_PUBLIC_KEY_HEX');
    const cleanRotId = String(rotationKeyId ?? '').trim() || 'secondary';
    if (cleanRotId === cleanKeyId) {
      throw new Error(
        `OTA_ROTATION_KEY_ID '${cleanRotId}' must differ from primary OTA_KEY_ID '${cleanKeyId}'.`,
      );
    }
    if (expectedPubBytes && crypto.timingSafeEqual(expectedPubBytes, rotBytes)) {
      throw new Error('OTA_ROTATION_PUBLIC_KEY_HEX must differ from OTA_PUBLIC_KEY_HEX.');
    }
  }

  if (privateKey) {
    if (privateKey.asymmetricKeyType !== 'ed25519') {
      throw new Error(
        `OTA_ED25519_PRIVATE_KEY_PEM must be an Ed25519 private key (got '${privateKey.asymmetricKeyType}').`,
      );
    }
    const derivedPubBytes = rawEd25519PublicKeyBytes(crypto.createPublicKey(privateKey));
    if (expectedPubBytes && !crypto.timingSafeEqual(derivedPubBytes, expectedPubBytes)) {
      throw new Error(
        `Private/public key mismatch: public key derived from OTA_ED25519_PRIVATE_KEY_PEM (${derivedPubBytes.toString('hex')}) does not match OTA_PUBLIC_KEY_HEX (${expectedPubBytes.toString('hex')}).`,
      );
    }
    return {
      keyId: cleanKeyId,
      publicKeyHex: derivedPubBytes.toString('hex'),
      revoked,
    };
  }

  return {
    keyId: cleanKeyId,
    publicKeyHex: expectedPubBytes ? expectedPubBytes.toString('hex') : null,
    revoked,
  };
}

function parseNonNegativeIntegerArg(raw, label) {
  if (typeof raw === 'boolean') {
    throw new Error(`${label} requires a non-negative integer value.`);
  }
  const trimmed = String(raw ?? '').trim();
  if (!/^[0-9]+$/.test(trimmed)) {
    throw new Error(`${label} must be a non-negative integer.`);
  }
  const value = Number(trimmed);
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new Error(`${label} must be a safe non-negative integer.`);
  }
  return value;
}

function parsePositiveIntegerArg(raw, label) {
  const value = parseNonNegativeIntegerArg(raw, label);
  if (value < 1) {
    throw new Error(`${label} must be a positive integer.`);
  }
  return value;
}

function validateBaseUrl(raw, allowInsecureLoopback) {
  if (typeof raw === 'boolean') {
    throw new Error('--base-url requires an HTTPS URL value.');
  }
  const trimmed = String(raw ?? '').trim();
  if (!trimmed || /[\s\x00-\x1f\x7f]/.test(trimmed)) {
    throw new Error('--base-url must be a non-empty HTTPS URL without whitespace or control characters.');
  }
  if (trimmed.includes('?') || trimmed.includes('#')) {
    throw new Error('--base-url must not contain query parameters or URL fragments.');
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error(`Invalid --base-url '${trimmed}'.`);
  }
  if (parsed.username || parsed.password) {
    throw new Error('--base-url must not contain embedded credentials.');
  }
  if (parsed.search || parsed.hash) {
    throw new Error('--base-url must not contain query parameters or URL fragments.');
  }
  if (!parsed.hostname) {
    throw new Error('--base-url must include a valid host.');
  }
  const isLoopbackLiteral = parsed.hostname === '127.0.0.1' || parsed.hostname === '[::1]';
  if (parsed.protocol === 'https:') {
    return trimmed.replace(/\/+$/, '');
  }
  if (parsed.protocol === 'http:' && allowInsecureLoopback && isLoopbackLiteral) {
    return trimmed.replace(/\/+$/, '');
  }
  throw new Error(`--base-url must use HTTPS (got '${parsed.protocol}//${parsed.hostname}').`);
}

function rejectSymlinksInDir(dirPath, rootDir) {
  for (const entry of fs.readdirSync(dirPath, { withFileTypes: true })) {
    if (path.basename(entry.name) !== entry.name) {
      throw new Error(`Invalid entry name in release-assets directory: '${entry.name}'`);
    }
    const entryPath = path.join(dirPath, entry.name);
    const lstat = fs.lstatSync(entryPath);
    if (lstat.isSymbolicLink() || entry.isSymbolicLink()) {
      const rel = path.relative(rootDir, entryPath).replace(/\\/g, '/') || entry.name;
      throw new Error(`Symbolic link rejected in release-assets directory: '${rel}'`);
    }
    if (lstat.isDirectory()) {
      rejectSymlinksInDir(entryPath, rootDir);
    }
  }
}

function cmdKeygen(args) {
  if (!args['out-dir'] || typeof args['out-dir'] !== 'string' || !args['out-dir'].trim()) {
    throw new Error('--out-dir is required for keygen; refusing to print private key contents to stdout.');
  }
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
  const privatePem = privateKey.export({ type: 'pkcs8', format: 'pem' });
  const publicHex = rawEd25519PublicKeyHex(publicKey);

  const dir = path.resolve(args['out-dir']);
  fs.mkdirSync(dir, { recursive: true });
  const privPath = path.join(dir, 'ota_ed25519_private.pem');
  const pubPath = path.join(dir, 'ota_ed25519_public.hex');
  fs.writeFileSync(privPath, privatePem, { mode: 0o600 });
  fs.writeFileSync(pubPath, `${publicHex}\n`, 'utf8');
  console.log(`Generated Ed25519 keypair in ${dir}`);
  console.log(`  Private key (SECRET - never commit!): ${privPath}`);
  console.log(`  Public key hex (32 bytes):            ${publicHex}`);
}

function classifyAsset(fileName) {
  const lower = fileName.toLowerCase();
  if (lower.endsWith('.exe') && lower.includes('setup')) {
    return { os: 'windows', arch: lower.includes('arm64') ? 'arm64' : 'x64', package_kind: 'inno_installer' };
  }
  if (lower.endsWith('.appimage')) {
    return { os: 'linux', arch: lower.includes('aarch64') || lower.includes('arm64') ? 'arm64' : 'x64', package_kind: 'appimage' };
  }
  if (lower.endsWith('.deb')) {
    return { os: 'linux', arch: lower.includes('arm64') ? 'arm64' : 'x64', package_kind: 'deb' };
  }
  if (lower.endsWith('.rpm')) {
    return { os: 'linux', arch: lower.includes('aarch64') || lower.includes('arm64') ? 'arm64' : 'x64', package_kind: 'rpm' };
  }
  if (
    lower.endsWith('.dmg') ||
    lower.endsWith('.pkg') ||
    lower.endsWith('.app.zip') ||
    ((lower.endsWith('.tar.gz') || lower.endsWith('.zip')) &&
      (lower.includes('mac') || lower.includes('darwin') || lower.includes('osx')))
  ) {
    throw new Error(`Unsupported macOS OTA asset '${fileName}' rejected; OTA supports Windows and Linux only.`);
  }
  return null;
}

function sha256File(filePath) {
  const noFollow =
    typeof fs.constants.O_NOFOLLOW === 'number' ? fs.constants.O_NOFOLLOW : 0;
  const fd = fs.openSync(filePath, fs.constants.O_RDONLY | noFollow);
  try {
    const stat = fs.fstatSync(fd);
    if (!stat.isFile()) {
      throw new Error(`Expected regular file when hashing '${filePath}'.`);
    }
    const hash = crypto.createHash('sha256');
    const data = fs.readFileSync(fd);
    hash.update(data);
    return {
      digest: hash.digest(),
      sizeBytes: data.length,
    };
  } finally {
    fs.closeSync(fd);
  }
}

function loadPrivateKey(args) {
  const envPem = process.env.OTA_ED25519_PRIVATE_KEY_PEM;
  const sourcePem =
    envPem && envPem.trim().length > 0
      ? envPem
      : args['private-key-file']
        ? fs.readFileSync(path.resolve(args['private-key-file']), 'utf8')
        : null;
  if (!sourcePem) {
    throw new Error('Missing Ed25519 private key. Set OTA_ED25519_PRIVATE_KEY_PEM or pass --private-key-file.');
  }
  let privateKey;
  try {
    privateKey = crypto.createPrivateKey(sourcePem);
  } catch {
    throw new Error('Malformed Ed25519 private key PEM.');
  }
  if (privateKey.asymmetricKeyType !== 'ed25519') {
    throw new Error(
      `Unsupported private key algorithm '${privateKey.asymmetricKeyType}'. Expected Ed25519.`,
    );
  }
  return privateKey;
}

function cmdValidateKeypair(args) {
  const publicOnly = Boolean(args['public-only']);
  const privateKey = publicOnly ? null : loadPrivateKey(args);
  const publicHex = args['public-key-hex'] ?? process.env.OTA_PUBLIC_KEY_HEX ?? '';
  const keyId = args['key-id'] ?? process.env.OTA_KEY_ID ?? 'primary';
  const rotationPublicHex =
    args['rotation-public-key-hex'] ?? process.env.OTA_ROTATION_PUBLIC_KEY_HEX ?? '';
  const rotationKeyId =
    args['rotation-key-id'] ?? process.env.OTA_ROTATION_KEY_ID ?? 'secondary';
  const revokedKeyIdsRaw =
    args['revoked-key-ids'] ?? process.env.OTA_REVOKED_KEY_IDS ?? '';

  const res = validateKeyConfig({
    privateKey,
    publicHex,
    keyId,
    rotationPublicHex,
    rotationKeyId,
    revokedKeyIdsRaw,
    requirePrivateMatch: true,
  });
  if (publicOnly) {
    console.log(`Validated OTA public key configuration (key_id=${res.keyId}, pub=${res.publicKeyHex}).`);
  } else {
    console.log(`Validated matching Ed25519 key pair (key_id=${res.keyId}, pub=${res.publicKeyHex}).`);
  }
}

function cmdSign(args) {
  const channel = String(args.channel || '').toLowerCase();
  if (!['stable', 'beta', 'dev'].includes(channel)) {
    throw new Error(`Invalid --channel '${channel}'. Expected stable, beta, or dev.`);
  }
  const version = String(args.version || '').trim().replace(/^v/i, '');
  if (!version) throw new Error('--version is required');
  const buildNumber =
    args.build !== undefined ? parseNonNegativeIntegerArg(args.build, '--build') : 1;
  const rustEngineVersion = String(args['engine-version'] || '0.1.0').trim();
  const sequence =
    args.sequence !== undefined ? parsePositiveIntegerArg(args.sequence, '--sequence') : 1;
  const keyId = String(args['key-id'] || 'primary').trim();
  const allowInsecureLoopback = Boolean(args['allow-insecure-loopback']);
  const baseUrl = validateBaseUrl(args['base-url'], allowInsecureLoopback);
  if (!args['assets-dir'] || args['assets-dir'] === true) {
    throw new Error('--assets-dir is required');
  }
  const assetsDir = path.resolve(String(args['assets-dir']));
  if (!args.out || args.out === true) {
    throw new Error('--out is required');
  }
  const outPath = path.resolve(String(args.out));
  let assetsDirLstat;
  try {
    assetsDirLstat = fs.lstatSync(assetsDir);
  } catch {
    throw new Error(`--assets-dir does not exist: ${assetsDir}`);
  }
  if (assetsDirLstat.isSymbolicLink()) {
    throw new Error(`--assets-dir must not be a symbolic link: ${assetsDir}`);
  }
  if (!assetsDirLstat.isDirectory()) {
    throw new Error(`--assets-dir is not a directory: ${assetsDir}`);
  }
  const realAssetsDir = fs.realpathSync(assetsDir);
  rejectSymlinksInDir(assetsDir, assetsDir);

  const privateKey = loadPrivateKey(args);
  const expectedPublicHex = args['expected-public-key-hex'] ?? process.env.OTA_PUBLIC_KEY_HEX ?? '';
  const rotationPublicHex =
    args['rotation-public-key-hex'] ?? process.env.OTA_ROTATION_PUBLIC_KEY_HEX ?? '';
  const rotationKeyId =
    args['rotation-key-id'] ?? process.env.OTA_ROTATION_KEY_ID ?? 'secondary';
  const revokedKeyIdsRaw =
    args['revoked-key-ids'] ?? process.env.OTA_REVOKED_KEY_IDS ?? '';
  const requireKeyMatch = Boolean(args['require-key-match']);
  validateKeyConfig({
    privateKey,
    publicHex: expectedPublicHex,
    keyId,
    rotationPublicHex,
    rotationKeyId,
    revokedKeyIdsRaw,
    requirePrivateMatch: requireKeyMatch,
  });
  const nowMs =
    args['now-ms'] !== undefined ? parsePositiveIntegerArg(args['now-ms'], '--now-ms') : Date.now();
  if (!Number.isSafeInteger(nowMs) || nowMs <= 0) {
    throw new Error('--now-ms must be a positive epoch timestamp in milliseconds.');
  }
  const expiresDays =
    args['expires-days'] !== undefined
      ? parsePositiveIntegerArg(args['expires-days'], '--expires-days')
      : 90;
  if (expiresDays > 3650) {
    throw new Error('--expires-days must be between 1 and 3650.');
  }
  const expiresAtMs = nowMs + expiresDays * 24 * 60 * 60 * 1000;
  if (!Number.isSafeInteger(expiresAtMs) || expiresAtMs <= nowMs) {
    throw new Error('Computed expires_at_ms is invalid or overflows safe integer range.');
  }

  let releaseNotes = String(args.notes || '');
  if (args['notes-file'] && fs.existsSync(args['notes-file'])) {
    releaseNotes = fs.readFileSync(args['notes-file'], 'utf8').trim();
  }

  const entries = fs
    .readdirSync(assetsDir, { withFileTypes: true })
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  const assets = [];
  const checksumLines = [];
  const seenTargets = new Set();

  for (const entry of entries) {
    const fileName = entry.name;
    const entryPath = path.join(assetsDir, fileName);
    const lstat = fs.lstatSync(entryPath);
    if (lstat.isSymbolicLink() || entry.isSymbolicLink()) {
      throw new Error(`Symbolic link rejected in release-assets directory: '${fileName}'`);
    }
    const meta = classifyAsset(fileName);
    if (!meta) continue;
    if (!lstat.isFile()) {
      throw new Error(`Expected regular file for release asset '${fileName}'`);
    }
    const realAssetPath = fs.realpathSync(entryPath);
    const rel = path.relative(realAssetsDir, realAssetPath);
    if (!rel || rel.startsWith('..') || path.isAbsolute(rel) || path.dirname(rel) !== '.') {
      throw new Error(`Resolved asset path escapes release-assets directory: '${fileName}'`);
    }
    const targetKey = `${meta.os}/${meta.arch}/${meta.package_kind}`;
    if (seenTargets.has(targetKey)) {
      throw new Error(`Duplicate asset target '${targetKey}' for '${fileName}'`);
    }
    seenTargets.add(targetKey);

    const { digest, sizeBytes } = sha256File(realAssetPath);
    const sha256Hex = digest.toString('hex');
    // Detached Ed25519 signature over the raw 32-byte SHA-256 digest (matches Rust verify_ed25519).
    const assetSigHex = crypto.sign(null, digest, privateKey).toString('hex');

    assets.push({
      os: meta.os,
      arch: meta.arch,
      package_kind: meta.package_kind,
      file_name: fileName,
      url: `${baseUrl}/${encodeURIComponent(fileName)}`,
      size_bytes: sizeBytes,
      sha256: sha256Hex,
      signature_hex: assetSigHex,
    });
    checksumLines.push(`${sha256Hex}  ${fileName}`);
  }

  if (assets.length === 0) {
    throw new Error(`No supported update assets (*.exe setup, *.AppImage, *.deb, *.rpm) found in ${assetsDir}`);
  }

  const manifest = {
    schema_version: 1,
    channel,
    sequence,
    version,
    build_number: buildNumber,
    rust_engine_version: rustEngineVersion,
    released_at_ms: nowMs,
    expires_at_ms: expiresAtMs,
    minimum_supported_version: args['min-version'] ? String(args['min-version']) : null,
    release_notes: releaseNotes,
    critical: Boolean(args.critical),
    assets,
  };

  // Sign exact canonical UTF-8 JSON bytes and store base64-encoded inside the envelope.
  const canonicalBytes = Buffer.from(JSON.stringify(manifest), 'utf8');
  const signatureHex = crypto.sign(null, canonicalBytes, privateKey).toString('hex');

  const envelope = {
    format: 'celestial-ota-v1',
    key_id: keyId,
    manifest_canonical_b64: canonicalBytes.toString('base64'),
    signature_hex: signatureHex,
  };

  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, `${JSON.stringify(envelope, null, 2)}\n`, 'utf8');
  console.log(`Signed ${channel} manifest (${assets.length} asset(s), seq=${sequence}) -> ${outPath}`);

  if (args['checksums-out']) {
    const checksumPath = path.resolve(String(args['checksums-out']));
    fs.mkdirSync(path.dirname(checksumPath), { recursive: true });
    fs.writeFileSync(checksumPath, `${checksumLines.join('\n')}\n`, 'utf8');
    console.log(`Wrote SHA-256 checksums -> ${checksumPath}`);
  }
}

const args = parseArgs(process.argv.slice(2));
const cmd = args._[0];

if (cmd === 'keygen') {
  cmdKeygen(args);
} else if (cmd === 'validate-keypair') {
  cmdValidateKeypair(args);
} else if (cmd === 'sign') {
  cmdSign(args);
} else {
  console.error('Usage: node scripts/ota/sign_manifest.mjs <keygen|validate-keypair|sign> [options]');
  process.exit(1);
}
