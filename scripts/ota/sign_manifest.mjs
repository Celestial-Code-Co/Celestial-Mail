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
 *   node scripts/ota/sign_manifest.mjs verify-manifest \
 *     --manifest <updates/stable.json> \
 *     --public-key-hex <64-hex> \
 *     --key-id <id> \
 *     [--rotation-public-key-hex <64-hex>] \
 *     [--rotation-key-id <id>] \
 *     [--revoked-key-ids <csv>] \
 *     [--expected-channel <stable|beta|dev>] \
 *     [--expected-version <semver>] \
 *     [--expected-build <uint>] \
 *     [--assets-dir <dir>]
 *
 * Private key is read from env `OTA_ED25519_PRIVATE_KEY_PEM` (preferred in CI)
 * or `--private-key-file <path>` (local testing only; never commit private keys!).
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

const COMMAND_FLAGS = Object.freeze({
  keygen: Object.freeze({
    'out-dir': 'value',
  }),
  'validate-keypair': Object.freeze({
    'key-id': 'value',
    'public-key-hex': 'value',
    'rotation-public-key-hex': 'value',
    'rotation-key-id': 'value',
    'revoked-key-ids': 'value',
    'private-key-file': 'value',
    'github-output': 'value',
    'public-only': 'boolean',
  }),
  sign: Object.freeze({
    channel: 'value',
    version: 'value',
    build: 'value',
    'engine-version': 'value',
    'min-version': 'value',
    sequence: 'value',
    'key-id': 'value',
    'base-url': 'value',
    'assets-dir': 'value',
    out: 'value',
    'expected-public-key-hex': 'value',
    'rotation-public-key-hex': 'value',
    'rotation-key-id': 'value',
    'revoked-key-ids': 'value',
    'private-key-file': 'value',
    notes: 'value',
    'notes-file': 'value',
    'now-ms': 'value',
    'expires-days': 'value',
    'checksums-out': 'value',
    'allow-insecure-loopback': 'boolean',
    'require-key-match': 'boolean',
    critical: 'boolean',
  }),
  'verify-manifest': Object.freeze({
    manifest: 'value',
    'public-key-hex': 'value',
    'key-id': 'value',
    'rotation-public-key-hex': 'value',
    'rotation-key-id': 'value',
    'revoked-key-ids': 'value',
    'expected-channel': 'value',
    'expected-version': 'value',
    'expected-build': 'value',
    'assets-dir': 'value',
  }),
});

// Flags that may legitimately carry an empty string when optional CI vars are unset.
const ALLOW_EMPTY_VALUE_FLAGS = new Set([
  'rotation-public-key-hex',
  'rotation-key-id',
  'revoked-key-ids',
  'notes',
]);

function parseArgs(argv) {
  const args = { _: [] };
  if (argv.length === 0) {
    return args;
  }
  const cmd = argv[0];
  if (!Object.prototype.hasOwnProperty.call(COMMAND_FLAGS, cmd)) {
    throw new Error(
      `Unknown command '${cmd}'. Expected one of: ${Object.keys(COMMAND_FLAGS).join(', ')}.`,
    );
  }
  const spec = COMMAND_FLAGS[cmd];
  args._.push(cmd);
  const seen = new Set();

  for (let i = 1; i < argv.length; i++) {
    const token = argv[i];
    if (!token.startsWith('--')) {
      throw new Error(`Unexpected positional argument or unknown flag '${token}' for command '${cmd}'.`);
    }
    if (token === '--') {
      throw new Error(`Unexpected '--' separator for command '${cmd}'.`);
    }
    const rawFlag = token.slice(2);
    const eqIdx = rawFlag.indexOf('=');
    const key = eqIdx === -1 ? rawFlag : rawFlag.slice(0, eqIdx);
    const hasInlineValue = eqIdx !== -1;
    const inlineValue = hasInlineValue ? rawFlag.slice(eqIdx + 1) : undefined;

    if (!key || !Object.prototype.hasOwnProperty.call(spec, key)) {
      throw new Error(`Unknown flag '--${key}' for command '${cmd}'.`);
    }
    if (seen.has(key)) {
      throw new Error(`Duplicate flag '--${key}' is not allowed.`);
    }
    seen.add(key);

    const kind = spec[key];
    if (kind === 'boolean') {
      if (hasInlineValue) {
        throw new Error(`Boolean flag '--${key}' does not accept a value.`);
      }
      args[key] = true;
      continue;
    }

    let val;
    if (hasInlineValue) {
      val = inlineValue;
    } else {
      const next = argv[i + 1];
      if (next === undefined || next.startsWith('--')) {
        throw new Error(`Flag '--${key}' requires a value.`);
      }
      val = next;
      i++;
    }

    if (!ALLOW_EMPTY_VALUE_FLAGS.has(key) && val.trim().length === 0) {
      throw new Error(`Flag '--${key}' requires a non-empty value.`);
    }
    args[key] = val;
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

const MAX_KEY_ID_BYTES = 128;
const MAX_SEMVER_BYTES = 64;
const SEMVER_RE = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-((0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*)(\.(0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*))*))?(\+([0-9a-zA-Z-]+(\.[0-9a-zA-Z-]+)*))?$/;

function validateKeyId(raw, label) {
  const s = String(raw ?? '');
  if (/[\x00-\x1f\x7f]/.test(s)) {
    throw new Error(`Invalid ${label}: contains control characters.`);
  }
  const trimmed = s.trim();
  if (!trimmed) {
    throw new Error(`Missing or empty signing key_id (${label}).`);
  }
  if (trimmed.length > MAX_KEY_ID_BYTES || /[^\x20-\x7e]/.test(trimmed)) {
    throw new Error(`Invalid ${label}: key_id must be ASCII and at most ${MAX_KEY_ID_BYTES} bytes.`);
  }
  if (/\s/.test(trimmed)) {
    throw new Error(`Invalid ${label}: key_id must not contain internal whitespace.`);
  }
  return trimmed;
}

function validateSemverStrict(raw, label) {
  const s = String(raw ?? '');
  if (!s || /[\x00-\x1f\x7f]/.test(s) || /[^\x20-\x7e]/.test(s)) {
    throw new Error(`Invalid ${label}: must be ASCII without control characters.`);
  }
  const trimmed = s.trim().replace(/^[vV]/, '');
  if (!trimmed || trimmed.length > MAX_SEMVER_BYTES || !SEMVER_RE.test(trimmed)) {
    throw new Error(`Invalid SemVer ${label} '${trimmed}'.`);
  }
  return trimmed;
}

function parseRevokedKeyIds(raw) {
  const out = [];
  for (const part of String(raw ?? '').split(',')) {
    if (/[\x00-\x1f\x7f]/.test(part)) {
      throw new Error('Invalid OTA_REVOKED_KEY_IDS: entry contains control characters.');
    }
    const id = part.trim();
    if (!id) continue;
    const validated = validateKeyId(id, 'OTA_REVOKED_KEY_IDS');
    if (!out.includes(validated)) {
      out.push(validated);
    }
  }
  return out;
}

function requireStringArg(value, label, fallback = undefined) {
  if (value === true) {
    throw new Error(`${label} requires a string value.`);
  }
  if (value === undefined || value === null) {
    return fallback;
  }
  return String(value);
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
  const cleanKeyId = validateKeyId(keyId, 'OTA_KEY_ID');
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
  const rawRotId = String(rotationKeyId ?? '');
  if (/[\x00-\x1f\x7f]/.test(rawRotId)) {
    throw new Error('Invalid OTA_ROTATION_KEY_ID: contains control characters.');
  }
  let rotInfo = null;
  let validatedRotIdWithoutPub = null;
  if (trimmedRot) {
    const rotBytes = parsePublicKeyHex(trimmedRot, 'OTA_ROTATION_PUBLIC_KEY_HEX');
    const cleanRotId = validateKeyId(rawRotId.trim() || 'secondary', 'OTA_ROTATION_KEY_ID');
    if (revoked.includes(cleanRotId)) {
      throw new Error(
        `Rotation key_id '${cleanRotId}' is listed in OTA_REVOKED_KEY_IDS. Remove or replace the revoked rotation key before releasing.`,
      );
    }
    if (cleanRotId === cleanKeyId) {
      throw new Error(
        `OTA_ROTATION_KEY_ID '${cleanRotId}' must differ from primary OTA_KEY_ID '${cleanKeyId}'.`,
      );
    }
    if (expectedPubBytes && crypto.timingSafeEqual(expectedPubBytes, rotBytes)) {
      throw new Error('OTA_ROTATION_PUBLIC_KEY_HEX must differ from OTA_PUBLIC_KEY_HEX.');
    }
    rotInfo = { keyId: cleanRotId, publicKeyHex: rotBytes.toString('hex') };
  } else if (rawRotId.trim() && rawRotId.trim() !== 'secondary') {
    const cleanRotId = validateKeyId(rawRotId, 'OTA_ROTATION_KEY_ID');
    if (revoked.includes(cleanRotId)) {
      throw new Error(
        `Rotation key_id '${cleanRotId}' is listed in OTA_REVOKED_KEY_IDS.`,
      );
    }
    if (cleanRotId === cleanKeyId) {
      throw new Error(
        `OTA_ROTATION_KEY_ID '${cleanRotId}' must differ from primary OTA_KEY_ID '${cleanKeyId}'.`,
      );
    }
    validatedRotIdWithoutPub = cleanRotId;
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
    if (rotInfo && crypto.timingSafeEqual(derivedPubBytes, Buffer.from(rotInfo.publicKeyHex, 'hex'))) {
      throw new Error('OTA_ROTATION_PUBLIC_KEY_HEX must differ from the active signing public key.');
    }
    return {
      keyId: cleanKeyId,
      publicKeyHex: derivedPubBytes.toString('hex'),
      rotation: rotInfo,
      rotationKeyIdOnly: validatedRotIdWithoutPub,
      revoked,
    };
  }

  return {
    keyId: cleanKeyId,
    publicKeyHex: expectedPubBytes ? expectedPubBytes.toString('hex') : null,
    rotation: rotInfo,
    rotationKeyIdOnly: validatedRotIdWithoutPub,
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
  fs.writeFileSync(privPath, privatePem, { mode: 0o600, flag: 'wx' });
  fs.writeFileSync(pubPath, `${publicHex}\n`, { encoding: 'utf8', flag: 'wx' });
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

const FORBIDDEN_ASSET_EXTS = ['.pem', '.key', '.pfx', '.p12', '.jks', '.keystore'];
const RESERVED_WINDOWS_NAMES = new Set([
  'CON', 'PRN', 'AUX', 'NUL',
  'COM1', 'COM2', 'COM3', 'COM4', 'COM5', 'COM6', 'COM7', 'COM8', 'COM9',
  'LPT1', 'LPT2', 'LPT3', 'LPT4', 'LPT5', 'LPT6', 'LPT7', 'LPT8', 'LPT9',
]);

function validateSafeAssetFileName(raw) {
  if (typeof raw !== 'string' || !raw || raw.length > 180) {
    throw new Error(`Invalid asset file_name '${raw}'.`);
  }
  if (raw === '.' || raw === '..' || raw.startsWith('.') || raw.startsWith(' ') || raw.endsWith('.') || raw.endsWith(' ')) {
    throw new Error(`Unsafe asset file_name '${raw}'.`);
  }
  if (/[\x00-\x1f\x7f/\\:*?"<>|]/.test(raw) || path.basename(raw) !== raw) {
    throw new Error(`Unsafe asset file_name '${raw}'.`);
  }
  const stem = raw.split('.')[0].trim().toUpperCase();
  if (RESERVED_WINDOWS_NAMES.has(stem)) {
    throw new Error(`Asset file_name '${raw}' uses a reserved Windows device name.`);
  }
  return raw;
}

function decodeCanonicalBase64Strict(raw, label) {
  if (typeof raw !== 'string' || raw.length === 0) {
    throw new Error(`Missing or empty ${label}.`);
  }
  if (/\s/.test(raw) || /[\x00-\x1f\x7f]/.test(raw)) {
    throw new Error(`Malformed canonical base64 in ${label}: whitespace or control characters are rejected.`);
  }
  if (raw.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/.test(raw)) {
    throw new Error(`Malformed canonical base64 in ${label}.`);
  }
  const decoded = Buffer.from(raw, 'base64');
  if (decoded.length === 0 || decoded.toString('base64') !== raw) {
    throw new Error(`Non-canonical base64 in ${label}.`);
  }
  return decoded;
}

function loadPrivateKey(args) {
  const envPem = process.env.OTA_ED25519_PRIVATE_KEY_PEM;
  const privFile = requireStringArg(args['private-key-file'], '--private-key-file', '');
  const sourcePem =
    envPem && envPem.trim().length > 0
      ? envPem
      : privFile
        ? fs.readFileSync(path.resolve(privFile), 'utf8')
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
  const publicHex = requireStringArg(args['public-key-hex'], '--public-key-hex', process.env.OTA_PUBLIC_KEY_HEX ?? '');
  const keyId = requireStringArg(args['key-id'], '--key-id', process.env.OTA_KEY_ID ?? 'primary');
  const rotationPublicHex = requireStringArg(
    args['rotation-public-key-hex'],
    '--rotation-public-key-hex',
    process.env.OTA_ROTATION_PUBLIC_KEY_HEX ?? '',
  );
  const rotationKeyId = requireStringArg(
    args['rotation-key-id'],
    '--rotation-key-id',
    process.env.OTA_ROTATION_KEY_ID ?? 'secondary',
  );
  const revokedKeyIdsRaw = requireStringArg(
    args['revoked-key-ids'],
    '--revoked-key-ids',
    process.env.OTA_REVOKED_KEY_IDS ?? '',
  );

  const res = validateKeyConfig({
    privateKey,
    publicHex,
    keyId,
    rotationPublicHex,
    rotationKeyId,
    revokedKeyIdsRaw,
    requirePrivateMatch: true,
  });

  const ghOut = requireStringArg(args['github-output'], '--github-output', '');
  if (ghOut) {
    // Emit strictly validated PUBLIC metadata only (never secrets/private key material).
    const lines = [
      `public_key_hex=${res.publicKeyHex}`,
      `key_id=${res.keyId}`,
      `rotation_public_key_hex=${res.rotation ? res.rotation.publicKeyHex : ''}`,
      `rotation_key_id=${res.rotation ? res.rotation.keyId : ''}`,
      `revoked_key_ids=${res.revoked.join(',')}`,
    ];
    fs.appendFileSync(ghOut, `${lines.join('\n')}\n`, 'utf8');
  }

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
  const version = validateSemverStrict(args.version, '--version');
  const buildNumber =
    args.build !== undefined ? parseNonNegativeIntegerArg(args.build, '--build') : 1;
  const rustEngineVersion = validateSemverStrict(args['engine-version'] || '0.1.0', '--engine-version');
  if (args['min-version']) {
    validateSemverStrict(args['min-version'], '--min-version');
  }
  const sequence =
    args.sequence !== undefined ? parsePositiveIntegerArg(args.sequence, '--sequence') : 1;
  const keyId = requireStringArg(args['key-id'], '--key-id', 'primary');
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
  const expectedPublicHex = requireStringArg(
    args['expected-public-key-hex'],
    '--expected-public-key-hex',
    process.env.OTA_PUBLIC_KEY_HEX ?? '',
  );
  const rotationPublicHex = requireStringArg(
    args['rotation-public-key-hex'],
    '--rotation-public-key-hex',
    process.env.OTA_ROTATION_PUBLIC_KEY_HEX ?? '',
  );
  const rotationKeyId = requireStringArg(
    args['rotation-key-id'],
    '--rotation-key-id',
    process.env.OTA_ROTATION_KEY_ID ?? 'secondary',
  );
  const revokedKeyIdsRaw = requireStringArg(
    args['revoked-key-ids'],
    '--revoked-key-ids',
    process.env.OTA_REVOKED_KEY_IDS ?? '',
  );
  const requireKeyMatch = Boolean(args['require-key-match']);
  const validatedCfg = validateKeyConfig({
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

  if (Object.prototype.hasOwnProperty.call(args, 'notes') && Object.prototype.hasOwnProperty.call(args, 'notes-file')) {
    throw new Error('Specify either --notes or --notes-file, not both.');
  }
  let releaseNotes = '';
  if (Object.prototype.hasOwnProperty.call(args, 'notes-file')) {
    const rawNotesFile = args['notes-file'];
    if (typeof rawNotesFile !== 'string' || !rawNotesFile.trim()) {
      throw new Error('--notes-file requires a non-empty path to a regular UTF-8 file.');
    }
    const notesPath = path.resolve(rawNotesFile);
    let nstat;
    try {
      nstat = fs.lstatSync(notesPath);
    } catch (e) {
      throw new Error(`--notes-file '${rawNotesFile}' does not exist or cannot be inspected: ${e.message}`);
    }
    if (nstat.isSymbolicLink() || !nstat.isFile()) {
      throw new Error(`--notes-file '${rawNotesFile}' must be a regular file (symlinks and directories rejected).`);
    }
    const noFollow =
      typeof fs.constants.O_NOFOLLOW === 'number' ? fs.constants.O_NOFOLLOW : 0;
    let nfd;
    try {
      nfd = fs.openSync(notesPath, fs.constants.O_RDONLY | noFollow);
    } catch (e) {
      throw new Error(`Failed opening --notes-file '${rawNotesFile}': ${e.message}`);
    }
    try {
      const fstat = fs.fstatSync(nfd);
      if (!fstat.isFile()) {
        throw new Error(`--notes-file '${rawNotesFile}' is not a regular file.`);
      }
      releaseNotes = fs.readFileSync(nfd, 'utf8').trim();
    } finally {
      fs.closeSync(nfd);
    }
  } else if (Object.prototype.hasOwnProperty.call(args, 'notes')) {
    releaseNotes = String(args.notes);
  }

  const entries = fs
    .readdirSync(assetsDir, { withFileTypes: true })
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  const assets = [];
  const checksumLines = [];
  const seenTargets = new Set();
  const seenNames = new Set();

  for (const entry of entries) {
    const fileName = entry.name;
    const entryPath = path.join(assetsDir, fileName);
    const lstat = fs.lstatSync(entryPath);
    if (lstat.isSymbolicLink() || entry.isSymbolicLink()) {
      throw new Error(`Symbolic link rejected in release-assets directory: '${fileName}'`);
    }
    const lowerName = fileName.toLowerCase();
    const normalizedLowerName = lowerName.trim().replace(/\.+$/, '');
    if (FORBIDDEN_ASSET_EXTS.some((ext) => lowerName.endsWith(ext) || normalizedLowerName.endsWith(ext))) {
      throw new Error(`Forbidden key/certificate file rejected in release-assets directory: '${fileName}'`);
    }
    const meta = classifyAsset(fileName);
    if (!meta) continue;
    const safeName = validateSafeAssetFileName(fileName);
    if (!lstat.isFile()) {
      throw new Error(`Expected regular file for release asset '${safeName}'`);
    }
    const realAssetPath = fs.realpathSync(entryPath);
    const rel = path.relative(realAssetsDir, realAssetPath);
    if (!rel || rel.startsWith('..') || path.isAbsolute(rel) || path.dirname(rel) !== '.') {
      throw new Error(`Resolved asset path escapes release-assets directory: '${safeName}'`);
    }
    const targetKey = `${meta.os}/${meta.arch}/${meta.package_kind}`;
    if (seenTargets.has(targetKey) || seenNames.has(safeName.toLowerCase())) {
      throw new Error(`Duplicate asset target '${targetKey}' for '${safeName}'`);
    }
    seenTargets.add(targetKey);
    seenNames.add(safeName.toLowerCase());

    const { digest, sizeBytes } = sha256File(realAssetPath);
    const sha256Hex = digest.toString('hex');
    // Detached Ed25519 signature over the raw 32-byte SHA-256 digest (matches Rust verify_ed25519).
    const assetSigHex = crypto.sign(null, digest, privateKey).toString('hex');

    assets.push({
      os: meta.os,
      arch: meta.arch,
      package_kind: meta.package_kind,
      file_name: safeName,
      url: `${baseUrl}/${encodeURIComponent(safeName)}`,
      size_bytes: sizeBytes,
      sha256: sha256Hex,
      signature_hex: assetSigHex,
    });
    checksumLines.push(`${sha256Hex}  ${safeName}`);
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
    key_id: validatedCfg.keyId,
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

function cmdVerifyManifest(args) {
  if (!args.manifest || args.manifest === true) {
    throw new Error('--manifest is required for verify-manifest.');
  }
  const manifestPath = path.resolve(String(args.manifest));
  const mstat = fs.lstatSync(manifestPath);
  if (mstat.isSymbolicLink() || !mstat.isFile()) {
    throw new Error(`Refusing non-regular manifest path: ${manifestPath}`);
  }
  const publicHex = requireStringArg(args['public-key-hex'], '--public-key-hex', process.env.OTA_PUBLIC_KEY_HEX ?? '');
  const keyId = requireStringArg(args['key-id'], '--key-id', process.env.OTA_KEY_ID ?? 'primary');
  const rotationPublicHex = requireStringArg(
    args['rotation-public-key-hex'],
    '--rotation-public-key-hex',
    process.env.OTA_ROTATION_PUBLIC_KEY_HEX ?? '',
  );
  const rotationKeyId = requireStringArg(
    args['rotation-key-id'],
    '--rotation-key-id',
    process.env.OTA_ROTATION_KEY_ID ?? 'secondary',
  );
  const revokedKeyIdsRaw = requireStringArg(
    args['revoked-key-ids'],
    '--revoked-key-ids',
    process.env.OTA_REVOKED_KEY_IDS ?? '',
  );
  const keyCfg = validateKeyConfig({
    privateKey: null,
    publicHex,
    keyId,
    rotationPublicHex,
    rotationKeyId,
    revokedKeyIdsRaw,
    requirePrivateMatch: true,
  });

  const trusted = new Map([[keyCfg.keyId, Buffer.from(keyCfg.publicKeyHex, 'hex')]]);
  if (keyCfg.rotation) {
    trusted.set(keyCfg.rotation.keyId, Buffer.from(keyCfg.rotation.publicKeyHex, 'hex'));
  }

  const envelope = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  if (!envelope || envelope.format !== 'celestial-ota-v1') {
    throw new Error(`Unsupported envelope format '${envelope?.format}'.`);
  }
  const envKeyId = validateKeyId(envelope.key_id, 'envelope.key_id');
  if (keyCfg.revoked.includes(envKeyId)) {
    throw new Error(`Manifest signing key_id '${envKeyId}' is revoked.`);
  }
  const rawPub = trusted.get(envKeyId);
  if (!rawPub) {
    throw new Error(`Manifest signing key_id '${envKeyId}' is not trusted.`);
  }
  if (typeof envelope.signature_hex !== 'string' || !/^[0-9a-fA-F]{128}$/.test(envelope.signature_hex.trim())) {
    throw new Error('Malformed Ed25519 manifest signature_hex.');
  }
  const canonicalBytes = decodeCanonicalBase64Strict(envelope.manifest_canonical_b64, 'manifest_canonical_b64');
  const pubKeyObj = crypto.createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, rawPub]),
    format: 'der',
    type: 'spki',
  });
  const sigBytes = Buffer.from(envelope.signature_hex.trim(), 'hex');
  if (!crypto.verify(null, canonicalBytes, pubKeyObj, sigBytes)) {
    throw new Error('Manifest Ed25519 signature verification failed.');
  }
  const manifest = JSON.parse(canonicalBytes.toString('utf8'));
  if (manifest.schema_version !== 1) {
    throw new Error(`Unsupported manifest schema_version '${manifest.schema_version}'.`);
  }
  if (args['expected-channel'] && manifest.channel !== String(args['expected-channel']).toLowerCase()) {
    throw new Error(`Manifest channel mismatch (expected '${args['expected-channel']}', got '${manifest.channel}').`);
  }
  if (args['expected-version']) {
    const expVer = validateSemverStrict(args['expected-version'], '--expected-version');
    if (manifest.version !== expVer) {
      throw new Error(`Manifest version mismatch (expected '${expVer}', got '${manifest.version}').`);
    }
  }
  if (args['expected-build'] !== undefined) {
    const expBuild = parseNonNegativeIntegerArg(args['expected-build'], '--expected-build');
    if (manifest.build_number !== expBuild) {
      throw new Error(`Manifest build_number mismatch (expected ${expBuild}, got ${manifest.build_number}).`);
    }
  }
  if (!Array.isArray(manifest.assets) || manifest.assets.length === 0) {
    throw new Error('Manifest declares no assets.');
  }
  const assetsDir = args['assets-dir'] && args['assets-dir'] !== true ? path.resolve(String(args['assets-dir'])) : null;
  const seenTargets = new Set();
  const seenNames = new Set();
  for (const asset of manifest.assets) {
    const safeName = validateSafeAssetFileName(asset.file_name);
    const meta = classifyAsset(safeName);
    const assetOs = String(asset.os || '').toLowerCase();
    const assetArch = String(asset.arch || '').toLowerCase();
    const assetKind = String(asset.package_kind || '').toLowerCase();
    if (!meta || meta.os !== assetOs || meta.arch !== assetArch || meta.package_kind !== assetKind) {
      throw new Error(`Unsupported or mismatched asset target '${assetOs}/${assetArch}/${assetKind}' for '${safeName}'.`);
    }
    const targetKey = `${assetOs}/${assetArch}/${assetKind}`;
    if (seenTargets.has(targetKey) || seenNames.has(safeName.toLowerCase())) {
      throw new Error(`Duplicate asset entry '${safeName}' (${targetKey}) in manifest.`);
    }
    seenTargets.add(targetKey);
    seenNames.add(safeName.toLowerCase());
    if (typeof asset.sha256 !== 'string' || !/^[0-9a-fA-F]{64}$/.test(asset.sha256.trim())) {
      throw new Error(`Invalid sha256 for asset '${safeName}'.`);
    }
    if (typeof asset.signature_hex !== 'string' || !/^[0-9a-fA-F]{128}$/.test(asset.signature_hex.trim())) {
      throw new Error(`Missing or invalid detached Ed25519 signature for asset '${safeName}'.`);
    }
    const digest = Buffer.from(asset.sha256.trim(), 'hex');
    const assetSig = Buffer.from(asset.signature_hex.trim(), 'hex');
    if (!crypto.verify(null, digest, pubKeyObj, assetSig)) {
      throw new Error(`Detached asset Ed25519 signature verification failed for '${safeName}'.`);
    }
    if (assetsDir) {
      const assetPath = path.join(assetsDir, safeName);
      const lstat = fs.lstatSync(assetPath);
      if (lstat.isSymbolicLink() || !lstat.isFile()) {
        throw new Error(`Asset '${safeName}' is missing or not a regular file.`);
      }
      const { digest: actualDigest, sizeBytes } = sha256File(assetPath);
      if (sizeBytes !== asset.size_bytes) {
        throw new Error(`Asset '${safeName}' size mismatch (manifest=${asset.size_bytes}, disk=${sizeBytes}).`);
      }
      if (!crypto.timingSafeEqual(actualDigest, digest)) {
        throw new Error(`Asset '${safeName}' SHA-256 mismatch against signed manifest.`);
      }
    }
  }
  console.log(`Verified signed ${manifest.channel} manifest v${manifest.version}+${manifest.build_number} (seq=${manifest.sequence}, key_id=${envKeyId}, assets=${manifest.assets.length}).`);
}

const args = parseArgs(process.argv.slice(2));
const cmd = args._[0];

if (cmd === 'keygen') {
  cmdKeygen(args);
} else if (cmd === 'validate-keypair') {
  cmdValidateKeypair(args);
} else if (cmd === 'sign') {
  cmdSign(args);
} else if (cmd === 'verify-manifest') {
  cmdVerifyManifest(args);
} else {
  console.error('Usage: node scripts/ota/sign_manifest.mjs <keygen|validate-keypair|sign|verify-manifest> [options]');
  process.exit(1);
}
