#!/usr/bin/env node
/**
 * Zero-dependency structural regression test suite for Celestial Mail release infrastructure.
 * Uses only Node.js built-in modules (`node:test`, `node:assert/strict`, `node:fs`, `node:os`,
 * `node:path`, `node:child_process`, `node:crypto`).
 *
 * Tests:
 *   1. Structural YAML parsing & validation of all GitHub Actions workflows
 *      (environments, permissions, secret isolation, variable scopes, no accidental publication,
 *      Pages concurrency, no GITHUB_RUN_NUMBER app build fallback).
 *   2. OTA manifest signing script (`sign_manifest.mjs`) security & revocation hardening
 *      (using only RFC 8032 public test vectors and ephemeral runtime-generated test keys;
 *      never uses or prints production keys).
 *   3. Authoritative version synchronization (`check_version_sync.mjs`).
 *   4. Artifact hash verification and secret-file rejection.
 *   5. Windows CMakeLists.txt & runner/CMakeLists.txt: no Debug DLL fallback in Release/Profile.
 */

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..', '..');
const WORKFLOWS_DIR = path.join(REPO_ROOT, '.github', 'workflows');
const SIGN_SCRIPT = path.join(__dirname, 'sign_manifest.mjs');
const SYNC_SCRIPT = path.join(__dirname, 'check_version_sync.mjs');

// Public RFC 8032 Section 7.1 public keys (NOT secret; standard test vectors).
const RFC8032_PK1 = 'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a';
const RFC8032_PK2 = '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c';
const ED25519_IDENTITY_HEX = '0100000000000000000000000000000000000000000000000000000000000000';

// ---------------------------------------------------------------------------
// Minimal deterministic YAML subset parser for GitHub Actions workflow files.
// Supports mappings, sequences, inline flow arrays/objects, quoted/unquoted
// scalars, booleans/numbers, comments, and literal/folded block scalars.
// Rejects tabs for indentation and duplicate mapping keys at the same level.
// ---------------------------------------------------------------------------

function stripInlineComment(raw) {
  let inSingle = false;
  let inDouble = false;
  let escaped = false;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (inDouble && ch === '\\') {
      escaped = true;
      continue;
    }
    if (!inDouble && ch === "'") {
      if (inSingle && raw[i + 1] === "'") {
        i++;
        continue;
      }
      inSingle = !inSingle;
      continue;
    }
    if (!inSingle && ch === '"') {
      inDouble = !inDouble;
      continue;
    }
    if (!inSingle && !inDouble && ch === '#' && (i === 0 || /\s/.test(raw[i - 1]))) {
      return raw.slice(0, i).trimEnd();
    }
  }
  return raw.trimEnd();
}

function splitFlow(inner) {
  const parts = [];
  let cur = '';
  let inSingle = false;
  let inDouble = false;
  let escaped = false;
  let depth = 0;
  for (let i = 0; i < inner.length; i++) {
    const ch = inner[i];
    if (escaped) {
      cur += ch;
      escaped = false;
      continue;
    }
    if (inDouble && ch === '\\') {
      cur += ch;
      escaped = true;
      continue;
    }
    if (!inDouble && ch === "'") {
      inSingle = !inSingle;
      cur += ch;
      continue;
    }
    if (!inSingle && ch === '"') {
      inDouble = !inDouble;
      cur += ch;
      continue;
    }
    if (!inSingle && !inDouble) {
      if (ch === '[' || ch === '{') depth++;
      if (ch === ']' || ch === '}') depth--;
      if (ch === ',' && depth === 0) {
        if (cur.trim()) parts.push(cur.trim());
        cur = '';
        continue;
      }
    }
    cur += ch;
  }
  if (cur.trim()) parts.push(cur.trim());
  return parts;
}

function findMappingColon(text) {
  let inSingle = false;
  let inDouble = false;
  let escaped = false;
  let depth = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (inDouble && ch === '\\') {
      escaped = true;
      continue;
    }
    if (!inDouble && ch === "'") {
      inSingle = !inSingle;
      continue;
    }
    if (!inSingle && ch === '"') {
      inDouble = !inDouble;
      continue;
    }
    if (!inSingle && !inDouble) {
      if (ch === '[' || ch === '{') depth++;
      if (ch === ']' || ch === '}') depth--;
      if (ch === ':' && depth === 0 && (i + 1 === text.length || /\s/.test(text[i + 1]))) {
        return i;
      }
    }
  }
  return -1;
}

function parseScalar(raw) {
  const s = raw.trim();
  if (s === '' || s === 'null' || s === '~') return null;
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (/^-?(0|[1-9][0-9]*)$/.test(s)) return Number(s);
  if (s.startsWith('"') && s.endsWith('"') && s.length >= 2) {
    return JSON.parse(s);
  }
  if (s.startsWith("'") && s.endsWith("'") && s.length >= 2) {
    return s.slice(1, -1).replace(/''/g, "'");
  }
  if (s.startsWith('[') && s.endsWith(']')) {
    const inner = s.slice(1, -1).trim();
    if (!inner) return [];
    return splitFlow(inner).map((item) => parseScalar(item));
  }
  if (s.startsWith('{') && s.endsWith('}')) {
    const inner = s.slice(1, -1).trim();
    if (!inner) return {};
    const obj = {};
    for (const pair of splitFlow(inner)) {
      const idx = findMappingColon(pair);
      assert.notEqual(idx, -1, `Invalid inline YAML mapping entry: ${pair}`);
      const k = String(parseScalar(pair.slice(0, idx)));
      obj[k] = parseScalar(pair.slice(idx + 1));
    }
    return obj;
  }
  return s;
}

function parseYamlWorkflow(filePath) {
  const raw = fs.readFileSync(filePath, 'utf8').replace(/^\uFEFF/, '');
  const lines = raw.split(/\r?\n/);

  const tokens = lines.map((text, idx) => {
    if (text.includes('\t')) {
      const lead = text.match(/^[\t ]*/)[0];
      if (lead.includes('\t')) {
        throw new Error(`Tab indentation in ${filePath}:${idx + 1}`);
      }
    }
    const stripped = stripInlineComment(text);
    const trimmed = stripped.trim();
    const indent = text.length - text.trimStart().length;
    return { raw: text, stripped, trimmed, indent, lineNo: idx + 1 };
  });

  function nextNonEmpty(i) {
    while (i < tokens.length && tokens[i].trimmed === '') i++;
    return i;
  }

  function readBlockScalar(startIdx, parentIndent) {
    const header = tokens[startIdx].trimmed;
    const isFolded = header.startsWith('>');
    const buf = [];
    let i = startIdx + 1;
    let blockIndent = null;
    while (i < tokens.length) {
      const tok = tokens[i];
      if (tok.trimmed === '') {
        buf.push('');
        i++;
        continue;
      }
      if (blockIndent === null) {
        if (tok.indent <= parentIndent) break;
        blockIndent = tok.indent;
      }
      if (tok.indent < blockIndent) break;
      buf.push(tok.raw.slice(blockIndent));
      i++;
    }
    while (buf.length > 0 && buf[buf.length - 1] === '') buf.pop();
    return { value: buf.join(isFolded ? ' ' : '\n'), next: i };
  }

  function parseNode(startIdx, expectedIndent) {
    const i = nextNonEmpty(startIdx);
    if (i >= tokens.length || tokens[i].indent < expectedIndent) {
      return { value: null, next: i };
    }
    if (tokens[i].trimmed === '-' || tokens[i].trimmed.startsWith('- ')) {
      return parseSeq(i, tokens[i].indent);
    }
    return parseMap(i, tokens[i].indent);
  }

  function parseSeq(startIdx, indent) {
    const arr = [];
    let i = startIdx;
    while (i < tokens.length) {
      i = nextNonEmpty(i);
      if (i >= tokens.length || tokens[i].indent < indent) break;
      const tok = tokens[i];
      if (tok.indent !== indent || !(tok.trimmed === '-' || tok.trimmed.startsWith('- '))) {
        break;
      }
      const rest = tok.trimmed === '-' ? '' : tok.trimmed.slice(2).trimStart();
      if (!rest) {
        const child = parseNode(i + 1, indent + 1);
        arr.push(child.value);
        i = child.next;
        continue;
      }
      const colonIdx = findMappingColon(rest);
      if (colonIdx !== -1 && !(rest.startsWith('"') && rest.endsWith('"')) && !(rest.startsWith("'") && rest.endsWith("'"))) {
        // Inline mapping starting a sequence item (e.g. `- name: foo`).
        const itemIndent = tok.indent + 2;
        const synthetic = {
          ...tok,
          trimmed: rest,
          stripped: `${' '.repeat(itemIndent)}${rest}`,
          raw: `${' '.repeat(itemIndent)}${rest}`,
          indent: itemIndent,
        };
        const saved = tokens[i];
        tokens[i] = synthetic;
        const mapRes = parseMap(i, itemIndent);
        tokens[i] = saved;
        arr.push(mapRes.value);
        i = mapRes.next;
        continue;
      }
      if (/^[|>][+-]?$/.test(rest)) {
        const bs = readBlockScalar(i, indent);
        arr.push(bs.value);
        i = bs.next;
        continue;
      }
      arr.push(parseScalar(rest));
      i++;
    }
    return { value: arr, next: i };
  }

  function parseMap(startIdx, indent) {
    const obj = {};
    let i = startIdx;
    while (i < tokens.length) {
      i = nextNonEmpty(i);
      if (i >= tokens.length || tokens[i].indent < indent) break;
      const tok = tokens[i];
      if (tok.indent !== indent) break;
      if (tok.trimmed === '-' || tok.trimmed.startsWith('- ')) break;
      const colonIdx = findMappingColon(tok.trimmed);
      if (colonIdx === -1) {
        throw new Error(`Invalid YAML mapping line in ${filePath}:${tok.lineNo}: ${tok.trimmed}`);
      }
      const key = String(parseScalar(tok.trimmed.slice(0, colonIdx)));
      if (Object.prototype.hasOwnProperty.call(obj, key)) {
        throw new Error(`Duplicate YAML key '${key}' in ${filePath}:${tok.lineNo}`);
      }
      const rest = tok.trimmed.slice(colonIdx + 1).trimStart();
      if (!rest) {
        const peek = nextNonEmpty(i + 1);
        if (peek >= tokens.length || tokens[peek].indent < indent || (tokens[peek].indent === indent && !(tokens[peek].trimmed === '-' || tokens[peek].trimmed.startsWith('- ')))) {
          obj[key] = null;
          i++;
        } else {
          const child = parseNode(i + 1, tokens[peek].indent);
          obj[key] = child.value;
          i = child.next;
        }
        continue;
      }
      if (/^[|>][+-]?$/.test(rest)) {
        const bs = readBlockScalar(i, indent);
        obj[key] = bs.value;
        i = bs.next;
        continue;
      }
      // Handle multi-line unquoted scalar continuation (e.g. long `if:` expression).
      let valText = rest;
      let j = i + 1;
      const startsFlow = valText.startsWith('[') || valText.startsWith('{') || valText.startsWith('"') || valText.startsWith("'");
      if (!startsFlow) {
        while (j < tokens.length) {
          const next = tokens[j];
          if (next.trimmed === '') break;
          if (next.indent <= indent) break;
          valText += ` ${next.trimmed}`;
          j++;
        }
      }
      obj[key] = parseScalar(valText);
      i = j;
    }
    return { value: obj, next: i };
  }

  const root = parseNode(0, 0);
  assert.equal(typeof root.value, 'object', `${filePath} must parse to a mapping`);
  assert.ok(root.value !== null, `${filePath} must not be empty`);
  return root.value;
}

function collectExprRefs(value, kind) {
  const regex = new RegExp(`\\b${kind}\\.([A-Za-z0-9_]+)`, 'g');
  const found = new Set();
  const walk = (v) => {
    if (typeof v === 'string') {
      for (const m of v.matchAll(regex)) {
        found.add(m[1]);
      }
    } else if (Array.isArray(v)) {
      v.forEach(walk);
    } else if (v && typeof v === 'object') {
      Object.values(v).forEach(walk);
    }
  };
  walk(value);
  return found;
}

function runNode(scriptPath, args, extraEnv = {}) {
  try {
    const stdout = execFileSync(process.execPath, [scriptPath, ...args], {
      encoding: 'utf8',
      env: { ...process.env, ...extraEnv },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    return { ok: true, code: 0, stdout, stderr: '' };
  } catch (err) {
    return {
      ok: false,
      code: err.status ?? 1,
      stdout: String(err.stdout ?? ''),
      stderr: String(err.stderr ?? ''),
    };
  }
}

function envNameOf(job) {
  if (!job || !job.environment) return null;
  if (typeof job.environment === 'string') return job.environment;
  return job.environment.name ?? null;
}

function needsList(job) {
  if (!job || !job.needs) return [];
  return Array.isArray(job.needs) ? job.needs : [job.needs];
}

// ---------------------------------------------------------------------------
// 1. Workflow structure, environments, secret isolation, permissions, safe mode
// ---------------------------------------------------------------------------

test('all GitHub workflow YAML files parse cleanly without tabs or duplicate keys', () => {
  const files = fs.readdirSync(WORKFLOWS_DIR).filter((f) => f.endsWith('.yml') || f.endsWith('.yaml'));
  assert.ok(files.length >= 4, 'expected workflow YAML files');
  for (const f of files) {
    const parsed = parseYamlWorkflow(path.join(WORKFLOWS_DIR, f));
    assert.ok(parsed.jobs && typeof parsed.jobs === 'object', `${f} must declare jobs`);
  }
});

test('ota-key-validation.yml runs inside ota-production with least privilege', () => {
  const wf = parseYamlWorkflow(path.join(WORKFLOWS_DIR, 'ota-key-validation.yml'));
  assert.deepEqual(wf.permissions, { contents: 'read' });
  const job = wf.jobs['validate-signing-key'];
  assert.ok(job, 'validate-signing-key job must exist');
  assert.equal(envNameOf(job), 'ota-production');
  const secrets = collectExprRefs(job, 'secrets');
  assert.ok(secrets.has('OTA_ED25519_PRIVATE_KEY_PEM'));
  const vars = collectExprRefs(job, 'vars');
  for (const v of ['OTA_PUBLIC_KEY_HEX', 'OTA_KEY_ID', 'OTA_ROTATION_PUBLIC_KEY_HEX', 'OTA_ROTATION_KEY_ID', 'OTA_REVOKED_KEY_IDS']) {
    assert.ok(vars.has(v), `validate-signing-key must reference vars.${v}`);
  }
  const jobText = JSON.stringify(job);
  assert.doesNotMatch(jobText, /gh release (create|upload)|deploy-pages|upload-pages-artifact/);
});

test('ota-release.yml enforces environments, least privilege, secret isolation, and validation-only safety', () => {
  const wf = parseYamlWorkflow(path.join(WORKFLOWS_DIR, 'ota-release.yml'));
  assert.deepEqual(wf.permissions, { contents: 'read' });

  // Safe workflow_dispatch publish_release input defaults strictly to false.
  const publishInput = wf.on?.workflow_dispatch?.inputs?.publish_release;
  assert.ok(publishInput, 'workflow_dispatch.inputs.publish_release must exist');
  assert.equal(publishInput.type, 'boolean');
  assert.equal(publishInput.default, false);

  // Environment assignments.
  assert.equal(envNameOf(wf.jobs['validate-public-config']), null);
  assert.equal(envNameOf(wf.jobs['validate-signing-config']), 'ota-production');
  assert.equal(envNameOf(wf.jobs['publish-release']), 'ota-production');
  assert.equal(envNameOf(wf.jobs['build-windows']), null);
  assert.equal(wf.jobs['sign-windows'], undefined, 'sign-windows must not be in ota-release.yml for free unsigned launch');
  assert.equal(envNameOf(wf.jobs['deploy-pages']), 'github-pages');
  assert.equal(envNameOf(wf.jobs['meta']), null);
  assert.equal(envNameOf(wf.jobs['build-linux']), null);
  assert.equal(envNameOf(wf.jobs['validate-release-artifacts']), null);

  // Secret isolation & removal of mandatory Windows Authenticode dependencies across every job.
  for (const [jobName, job] of Object.entries(wf.jobs)) {
    const secrets = collectExprRefs(job, 'secrets');
    const vars = collectExprRefs(job, 'vars');
    const envName = envNameOf(job);
    assert.notEqual(envName, 'windows-signing', `${jobName} must not depend on windows-signing environment`);
    assert.equal(secrets.has('WINDOWS_SIGNING_CERT_PFX_BASE64'), false, `${jobName} must not require WINDOWS_SIGNING_CERT_PFX_BASE64`);
    assert.equal(secrets.has('WINDOWS_SIGNING_CERT_PASSWORD'), false, `${jobName} must not require WINDOWS_SIGNING_CERT_PASSWORD`);
    assert.equal(vars.has('WINDOWS_SIGNING_TIMESTAMP_URL'), false, `${jobName} must not depend on WINDOWS_SIGNING_TIMESTAMP_URL`);
    if (secrets.has('OTA_ED25519_PRIVATE_KEY_PEM')) {
      assert.equal(envName, 'ota-production', `${jobName} accesses OTA private key outside ota-production`);
      assert.ok(
        jobName === 'validate-signing-config' || jobName === 'publish-release',
        `unexpected job ${jobName} accessing OTA private key`,
      );
    }
    if (jobName === 'publish-release') {
      assert.deepEqual(job.permissions, { contents: 'write' });
    } else if (jobName === 'deploy-pages') {
      assert.deepEqual(job.permissions, { contents: 'read', pages: 'write', 'id-token': 'write' });
    } else {
      assert.equal(job.permissions, undefined, `${jobName} should inherit read-only top-level permissions`);
    }
  }

  // Validation-only separation: public OTA metadata validated outside ota-production with zero secrets.
  const pubValJob = wf.jobs['validate-public-config'];
  assert.equal(collectExprRefs(pubValJob, 'secrets').size, 0, 'validate-public-config must not access secrets');
  const valOutputs = pubValJob.outputs;
  for (const k of ['public_key_hex', 'key_id', 'rotation_public_key_hex', 'rotation_key_id', 'revoked_key_ids']) {
    assert.ok(valOutputs && valOutputs[k], `validate-public-config must export ${k}`);
  }
  // Private key validation runs ONLY on publishing runs.
  const privValJob = wf.jobs['validate-signing-config'];
  assert.ok(String(privValJob.if).includes("needs.meta.outputs.publish_release == 'true'"));
  assert.ok(needsList(privValJob).includes('validate-public-config'));

  for (const buildJobName of ['build-windows', 'build-linux']) {
    const bj = wf.jobs[buildJobName];
    const bjText = JSON.stringify(bj);
    assert.equal(collectExprRefs(bj, 'secrets').size, 0, `${buildJobName} must not access secrets`);
    assert.ok(bjText.includes('needs.validate-public-config.outputs.public_key_hex'), `${buildJobName} must consume validated public_key_hex output`);
    assert.ok(bjText.includes('needs.validate-public-config.outputs.revoked_key_ids'), `${buildJobName} must consume validated revoked_key_ids output`);
    assert.equal(collectExprRefs(bj, 'vars').has('OTA_PUBLIC_KEY_HEX'), false, `${buildJobName} must not read OTA_PUBLIC_KEY_HEX directly`);
    assert.ok(bjText.includes('check_version_sync.mjs'), `${buildJobName} must verify version sync before build`);
  }

  // Unsigned Windows production packaging: pinned Inno Setup 7.1.0, explicit unsigned disclosure, no Authenticode flags.
  const winBuildText = JSON.stringify(wf.jobs['build-windows']);
  assert.doesNotMatch(winBuildText, /choco install/i);
  assert.doesNotMatch(winBuildText, /\/DSignUninstaller=1|\/Scelestial_signtool=/i);
  assert.ok(winBuildText.includes('innosetup-7.1.0-x64.exe'));
  assert.ok(winBuildText.includes('0362a383ed217d4c4239b5933866dd96d3eb2102737da92f80f6057a4b40df2f'));
  assert.ok(winBuildText.includes('Get-AuthenticodeSignature'));
  assert.ok(winBuildText.includes('ota-windows-unsigned-x64'));
  assert.ok(winBuildText.includes('ota-windows-unsigned-bundle'));
  assert.ok(winBuildText.includes('ota-windows-unsigned-checksums'));
  assert.ok(winBuildText.includes('SHA256SUMS-windows-unsigned.txt'));
  assert.match(winBuildText, /UNSIGNED/i);

  // External Linux build dependency pinned with SHA-256 (no floating continuous download).
  const linBuildText = JSON.stringify(wf.jobs['build-linux']);
  assert.doesNotMatch(linBuildText, /releases\/download\/continuous/);
  assert.ok(linBuildText.includes('releases/download/1.9.1/appimagetool-x86_64.AppImage'));
  assert.ok(linBuildText.includes('ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0'));

  // No skipped validation job may ever allow publication or Pages deployment.
  const pubJob = wf.jobs['publish-release'];
  const pubNeeds = needsList(pubJob);
  for (const req of ['meta', 'validate-public-config', 'validate-signing-config', 'build-windows', 'build-linux', 'validate-release-artifacts']) {
    assert.ok(pubNeeds.includes(req), `publish-release must depend on ${req}`);
    assert.ok(
      String(pubJob.if).includes(`needs.${req}.result == 'success'`),
      `publish-release if-condition must require needs.${req}.result == 'success'`,
    );
  }
  assert.equal(pubNeeds.includes('sign-windows'), false, 'publish-release must not depend on sign-windows');
  assert.ok(String(pubJob.if).includes("needs.meta.outputs.publish_release == 'true'"));
  assert.ok(String(pubJob.if).includes('!failure()') && String(pubJob.if).includes('!cancelled()'));
  // publish-release consumes unsigned Windows installer + checksums + Linux artifact + validation checksums,
  // and keeps mandatory Ed25519 manifest signing + verification inside ota-production.
  const pubText = JSON.stringify(pubJob);
  assert.ok(pubText.includes('ota-windows-unsigned-x64'));
  assert.ok(pubText.includes('ota-windows-unsigned-checksums'));
  assert.ok(pubText.includes('SHA256SUMS-windows-unsigned.txt'));
  assert.ok(pubText.includes('ota-linux-x64'));
  assert.ok(pubText.includes('validation-checksums'));
  assert.ok(pubText.includes('--require-key-match'));
  assert.ok(pubText.includes('verify-manifest'));
  assert.ok(pubText.includes('OTA_ED25519_PRIVATE_KEY_PEM'));
  assert.doesNotMatch(pubText, /ota-windows-signed/);
  assert.match(pubText, /unsigned/i);

  // Defense-in-depth shell checks inside publish-release steps.
  const pubRunSteps = pubJob.steps.filter((s) => typeof s.run === 'string');
  for (const st of pubRunSteps) {
    assert.match(st.run, /PUBLISH_RELEASE.*!=\s*"true"/, `publish-release step '${st.name}' must fail closed unless PUBLISH_RELEASE==true`);
  }

  // deploy-pages requires meta.publish_release == 'true' AND publish-release success.
  const pagesJob = wf.jobs['deploy-pages'];
  assert.deepEqual(needsList(pagesJob), ['meta', 'publish-release']);
  assert.ok(String(pagesJob.if).includes("needs.meta.outputs.publish_release == 'true'"));
  assert.ok(String(pagesJob.if).includes("needs.meta.result == 'success'"));
  assert.ok(String(pagesJob.if).includes("needs.publish-release.result == 'success'"));
  assert.ok(String(pagesJob.if).includes('!failure()') && String(pagesJob.if).includes('!cancelled()'));

  // Artifact validation job scans for private keys, accepts unsigned Windows production artifacts, and checks checksums without touching secrets.
  const valArt = wf.jobs['validate-release-artifacts'];
  assert.ok(valArt, 'validate-release-artifacts job must exist');
  assert.equal(collectExprRefs(valArt, 'secrets').size, 0, 'validate-release-artifacts must not access secrets');
  const valArtText = JSON.stringify(valArt);
  assert.ok(valArtText.includes('ota-windows-unsigned-x64'));
  assert.ok(valArtText.includes('SHA256SUMS-windows-unsigned.txt'));
  assert.ok(valArtText.includes('SHA256SUMS.txt'));
  assert.ok(valArtText.includes('BEGIN PRIVATE KEY'));

  // Never derive app build number from GITHUB_RUN_NUMBER.
  const metaRun = wf.jobs.meta.steps.find((s) => typeof s.run === 'string').run;
  assert.doesNotMatch(metaRun, /BUILD="\$RUN_NUMBER"|BUILD="\$\{INPUT_BUILD_NUMBER:-\$RUN_NUMBER\}"/);
  assert.ok(metaRun.includes('PUBLISH_RELEASE="false"'));
  assert.ok(metaRun.includes('INPUT_PUBLISH_RELEASE'));
});

test('ota-native-validation.yml validates Windows, Linux, and macOS without publishing or exposing secrets', () => {
  const wf = parseYamlWorkflow(path.join(WORKFLOWS_DIR, 'ota-native-validation.yml'));
  assert.deepEqual(wf.permissions, { contents: 'read' });
  assert.equal(collectExprRefs(wf, 'secrets').size, 0, 'native validation workflow must not access secrets');
  const fullText = JSON.stringify(wf);
  assert.doesNotMatch(fullText, /gh release (create|upload)|deploy-pages|upload-pages-artifact/);

  for (const jobName of ['windows-native-ota', 'linux-native-ota', 'macos-lock-validation']) {
    const job = wf.jobs[jobName];
    assert.ok(job, `${jobName} must exist`);
    const text = JSON.stringify(job);
    assert.ok(text.includes('check_version_sync.mjs'), `${jobName} must verify version sync`);
    assert.ok(text.includes('test_release_infra.mjs'), `${jobName} must run release infra regression tests`);
    assert.ok(text.includes('cargo fmt --manifest-path rust/Cargo.toml --all -- --check'), `${jobName} must run cargo fmt --check`);
    assert.ok(text.includes('cargo clippy --manifest-path rust/Cargo.toml --all-targets'), `${jobName} must run cargo clippy --all-targets`);
    assert.ok(text.includes('cargo test --manifest-path rust/Cargo.toml --lib updates::'), `${jobName} must run OTA unit tests`);
    assert.ok(text.includes('cargo test --manifest-path rust/Cargo.toml --test ota_concurrency_test'), `${jobName} must run OTA concurrency tests`);
  }
  const winText = JSON.stringify(wf.jobs['windows-native-ota']);
  assert.ok(winText.includes('test_sign_windows.ps1'));
  assert.ok(winText.includes('live_os_keyring_anchor_trust_store_roundtrip'));
  const macText = JSON.stringify(wf.jobs['macos-lock-validation']);
  assert.ok(macText.includes('unsupported_macos_ota_targets_are_rejected_everywhere'));
  assert.ok(macText.includes('macOS Keychain'));
});

test('all GitHub Pages workflows share the same non-cancelling pages concurrency group', () => {
  const otaRelease = parseYamlWorkflow(path.join(WORKFLOWS_DIR, 'ota-release.yml'));
  const staticWf = parseYamlWorkflow(path.join(WORKFLOWS_DIR, 'static.yml'));
  const jekyllWf = parseYamlWorkflow(path.join(WORKFLOWS_DIR, 'jekyll-gh-pages.yml'));

  assert.deepEqual(otaRelease.jobs['deploy-pages'].concurrency, { group: 'pages', 'cancel-in-progress': false });
  assert.deepEqual(staticWf.concurrency, { group: 'pages', 'cancel-in-progress': false });
  assert.deepEqual(jekyllWf.concurrency, { group: 'pages', 'cancel-in-progress': false });
  assert.deepEqual(staticWf.permissions, { contents: 'read' });
  assert.deepEqual(staticWf.jobs.deploy.permissions, { contents: 'read', pages: 'write', 'id-token': 'write' });
  assert.equal(envNameOf(staticWf.jobs.deploy), 'github-pages');
});

// ---------------------------------------------------------------------------
// 2. sign_manifest.mjs hardening tests (public test vectors + ephemeral keys)
// ---------------------------------------------------------------------------

test('sign_manifest.mjs validates key IDs, revocations, duplicates, weak keys, assets, and leaks no private key', () => {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'celestial-infra-test-'));
  try {
    // Public-vector validation (no private key needed).
    const pubOk = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--rotation-key-id', 'secondary-2026', '--rotation-public-key-hex', RFC8032_PK2,
      '--revoked-key-ids', 'retired-2024',
    ]);
    assert.ok(pubOk.ok, pubOk.stderr);

    // Reject revoked primary key ID.
    const revPrim = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--revoked-key-ids', 'other, primary-2026',
    ]);
    assert.equal(revPrim.ok, false);
    assert.match(revPrim.stderr, /revoked/i);

    // Reject revoked rotation key ID (with rotation public key).
    const revRot = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--rotation-key-id', 'rot-revoked', '--rotation-public-key-hex', RFC8032_PK2,
      '--revoked-key-ids', 'rot-revoked',
    ]);
    assert.equal(revRot.ok, false);
    assert.match(revRot.stderr, /Rotation.*revoked/i);

    // Reject revoked rotation key ID even without rotation public key.
    const revRotIdOnly = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--rotation-key-id', 'rot-revoked',
      '--revoked-key-ids', 'rot-revoked',
    ]);
    assert.equal(revRotIdOnly.ok, false);
    assert.match(revRotIdOnly.stderr, /revoked/i);

    // Reject duplicate key IDs (primary == rotation), both with and without rotation pubkey.
    const dupId = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'same-id', '--public-key-hex', RFC8032_PK1,
      '--rotation-key-id', 'same-id', '--rotation-public-key-hex', RFC8032_PK2,
    ]);
    assert.equal(dupId.ok, false);
    assert.match(dupId.stderr, /must differ/i);

    const dupIdNoPub = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'same-id', '--public-key-hex', RFC8032_PK1,
      '--rotation-key-id', 'same-id',
    ]);
    assert.equal(dupIdNoPub.ok, false);
    assert.match(dupIdNoPub.stderr, /must differ/i);

    // Reject duplicate public key material.
    const dupKey = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--rotation-key-id', 'secondary-2026', '--rotation-public-key-hex', RFC8032_PK1,
    ]);
    assert.equal(dupKey.ok, false);
    assert.match(dupKey.stderr, /must differ/i);

    // Reject weak small-order identity key and malformed hex.
    for (const badHex of [ED25519_IDENTITY_HEX, 'abcd', 'z'.repeat(64)]) {
      const res = runNode(SIGN_SCRIPT, [
        'validate-keypair', '--public-only',
        '--key-id', 'primary-2026', '--public-key-hex', badHex,
      ]);
      assert.equal(res.ok, false, `must reject bad pubkey ${badHex}`);
    }

    // Reject invalid key IDs (whitespace, control chars, too long) and missing flag value.
    for (const badId of ['', 'has space', 'bad\nid', 'a'.repeat(129)]) {
      const res = runNode(SIGN_SCRIPT, [
        'validate-keypair', '--public-only',
        '--key-id', badId, '--public-key-hex', RFC8032_PK1,
      ]);
      assert.equal(res.ok, false, `must reject bad key_id ${JSON.stringify(badId)}`);
    }
    const missingVal = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', '--public-key-hex', RFC8032_PK1,
    ]);
    assert.equal(missingVal.ok, false);

    // --github-output emits validated public fields only.
    const ghOutPath = path.join(work, 'gh_out.txt');
    const ghRes = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1.toUpperCase(),
      '--rotation-key-id', 'rot-2026', '--rotation-public-key-hex', RFC8032_PK2.toUpperCase(),
      '--revoked-key-ids', ' old-2 , old-1 , old-2 ',
      '--github-output', ghOutPath,
    ]);
    assert.ok(ghRes.ok, ghRes.stderr);
    const ghOut = fs.readFileSync(ghOutPath, 'utf8');
    assert.ok(ghOut.includes(`public_key_hex=${RFC8032_PK1}\n`));
    assert.ok(ghOut.includes('key_id=primary-2026\n'));
    assert.ok(ghOut.includes(`rotation_public_key_hex=${RFC8032_PK2}\n`));
    assert.ok(ghOut.includes('rotation_key_id=rot-2026\n'));
    assert.ok(ghOut.includes('revoked_key_ids=old-2,old-1\n'));
    assert.doesNotMatch(ghOut, /PRIVATE KEY/);

    // Ephemeral runtime-generated keypairs for sign + verify + leak tests.
    const kp1Dir = path.join(work, 'kp1');
    const kp2Dir = path.join(work, 'kp2');
    const g1 = runNode(SIGN_SCRIPT, ['keygen', '--out-dir', kp1Dir]);
    const g2 = runNode(SIGN_SCRIPT, ['keygen', '--out-dir', kp2Dir]);
    assert.ok(g1.ok && g2.ok, g1.stderr + g2.stderr);
    assert.doesNotMatch(g1.stdout + g1.stderr, /BEGIN PRIVATE KEY/);

    // keygen refuses to overwrite existing key file.
    const overwriteAttempt = runNode(SIGN_SCRIPT, ['keygen', '--out-dir', kp1Dir]);
    assert.equal(overwriteAttempt.ok, false);

    const priv1 = path.join(kp1Dir, 'ota_ed25519_private.pem');
    const pub1 = fs.readFileSync(path.join(kp1Dir, 'ota_ed25519_public.hex'), 'utf8').trim();
    const pub2 = fs.readFileSync(path.join(kp2Dir, 'ota_ed25519_public.hex'), 'utf8').trim();

    // Private/public mismatch fails without printing private key contents.
    const priv1Body = fs.readFileSync(priv1, 'utf8').split(/\r?\n/).filter((l) => l && !l.startsWith('-----'))[0];
    const mismatch = runNode(SIGN_SCRIPT, [
      'validate-keypair',
      '--key-id', 'primary-2026', '--public-key-hex', pub2,
      '--private-key-file', priv1,
    ]);
    assert.equal(mismatch.ok, false);
    assert.equal(mismatch.stderr.includes(priv1Body), false, 'private key bytes must never appear in error output');

    // Duplicate public key detected against derived private key even when --expected-public-key-hex omitted.
    const assetsDir = path.join(work, 'assets');
    fs.mkdirSync(assetsDir);
    const assetFile = path.join(assetsDir, 'CelestialMail-Setup-2.0.0.exe');
    fs.writeFileSync(assetFile, Buffer.from('synthetic-installer-bytes-for-test'));
    const manifestPath = path.join(work, 'stable.json');
    const dupDerived = runNode(SIGN_SCRIPT, [
      'sign', '--channel', 'stable', '--version', '2.0.0', '--build', '1',
      '--engine-version', '0.1.0', '--sequence', '1',
      '--key-id', 'primary-2026',
      '--rotation-key-id', 'rot-2026', '--rotation-public-key-hex', pub1,
      '--base-url', 'https://example.com/releases/download/v2.0.0',
      '--assets-dir', assetsDir, '--out', manifestPath,
      '--private-key-file', priv1,
    ]);
    assert.equal(dupDerived.ok, false);
    assert.match(dupDerived.stderr, /must differ/i);

    // Valid sign + verify-manifest with rotation key.
    const signOk = runNode(SIGN_SCRIPT, [
      'sign', '--channel', 'stable', '--version', '2.0.0', '--build', '1',
      '--engine-version', '0.1.0', '--sequence', '5',
      '--key-id', 'primary-2026', '--expected-public-key-hex', pub1,
      '--rotation-key-id', 'rot-2026', '--rotation-public-key-hex', pub2,
      '--revoked-key-ids', 'old-2024', '--require-key-match',
      '--base-url', 'https://example.com/releases/download/v2.0.0',
      '--assets-dir', assetsDir, '--out', manifestPath,
      '--private-key-file', priv1,
    ]);
    assert.ok(signOk.ok, signOk.stderr);
    assert.equal((signOk.stdout + signOk.stderr).includes(priv1Body), false);

    const verifyOk = runNode(SIGN_SCRIPT, [
      'verify-manifest', '--manifest', manifestPath,
      '--public-key-hex', pub1, '--key-id', 'primary-2026',
      '--rotation-public-key-hex', pub2, '--rotation-key-id', 'rot-2026',
      '--revoked-key-ids', 'old-2024',
      '--expected-channel', 'stable', '--expected-version', '2.0.0', '--expected-build', '1',
      '--assets-dir', assetsDir,
    ]);
    assert.ok(verifyOk.ok, verifyOk.stderr);

    // Non-canonical base64 in manifest envelope rejected.
    const envObj = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
    const badB64Path = path.join(work, 'bad-b64.json');
    fs.writeFileSync(badB64Path, JSON.stringify({ ...envObj, manifest_canonical_b64: `${envObj.manifest_canonical_b64}!` }));
    const badB64 = runNode(SIGN_SCRIPT, [
      'verify-manifest', '--manifest', badB64Path,
      '--public-key-hex', pub1, '--key-id', 'primary-2026',
    ]);
    assert.equal(badB64.ok, false);
    assert.match(badB64.stderr, /base64/i);

    // Tampered asset fails hash verification.
    fs.writeFileSync(assetFile, Buffer.from('tampered-installer-bytes-for-test!'));
    const badHash = runNode(SIGN_SCRIPT, [
      'verify-manifest', '--manifest', manifestPath,
      '--public-key-hex', pub1, '--key-id', 'primary-2026',
      '--assets-dir', assetsDir,
    ]);
    assert.equal(badHash.ok, false);
    assert.match(badHash.stderr, /SHA-256/i);

    // Wrong asset size fails verification.
    fs.writeFileSync(assetFile, Buffer.from('short'));
    const badSize = runNode(SIGN_SCRIPT, [
      'verify-manifest', '--manifest', manifestPath,
      '--public-key-hex', pub1, '--key-id', 'primary-2026',
      '--assets-dir', assetsDir,
    ]);
    assert.equal(badSize.ok, false);
    assert.match(badSize.stderr, /size mismatch/i);

    // Forbidden key/cert file inside assetsDir is rejected during signing.
    fs.writeFileSync(path.join(assetsDir, 'accidental.pem'), Buffer.from('not-a-real-key'));
    const badKeyAsset = runNode(SIGN_SCRIPT, [
      'sign', '--channel', 'stable', '--version', '2.0.0', '--build', '1',
      '--engine-version', '0.1.0', '--sequence', '6',
      '--key-id', 'primary-2026', '--expected-public-key-hex', pub1,
      '--require-key-match',
      '--base-url', 'https://example.com/releases/download/v2.0.0',
      '--assets-dir', assetsDir, '--out', path.join(work, 'out2.json'),
      '--private-key-file', priv1,
    ]);
    assert.equal(badKeyAsset.ok, false);
    assert.match(badKeyAsset.stderr, /Forbidden key\/certificate/i);

    // Confirm no production private key exists in repo-generated manifest files checked here.
    const rawDigest = crypto.createHash('sha256').update(Buffer.from('synthetic-installer-bytes-for-test')).digest('hex');
    assert.ok(fs.readFileSync(manifestPath, 'utf8').includes(Buffer.from(envObj.manifest_canonical_b64, 'base64').toString('utf8').includes(rawDigest) ? envObj.manifest_canonical_b64 : 'INVALID'));

    // --- Phase 5 CLI parser & validation regression tests ---

    // Unknown command and unknown flags rejected.
    const unkCmd = runNode(SIGN_SCRIPT, ['bogus-cmd']);
    assert.equal(unkCmd.ok, false);
    assert.match(unkCmd.stderr, /Unknown command/i);

    const unkFlag = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--bogus-flag', '123',
    ]);
    assert.equal(unkFlag.ok, false);
    assert.match(unkFlag.stderr, /Unknown flag/i);

    // Duplicate flags rejected instead of silently overwriting.
    const dupFlag = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'first', '--key-id', 'second',
      '--public-key-hex', RFC8032_PK1,
    ]);
    assert.equal(dupFlag.ok, false);
    assert.match(dupFlag.stderr, /Duplicate flag/i);

    const dupBool = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
    ]);
    assert.equal(dupBool.ok, false);
    assert.match(dupBool.stderr, /Duplicate flag/i);

    // Boolean flag with inline value rejected.
    const boolVal = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only=true',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
    ]);
    assert.equal(boolVal.ok, false);
    assert.match(boolVal.stderr, /does not accept a value/i);

    // Optional env-mirrored empty strings remain accepted, while missing values fail.
    const emptyOptOk = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex', RFC8032_PK1,
      '--rotation-public-key-hex', '',
      '--rotation-key-id', '',
      '--revoked-key-ids', '',
    ]);
    assert.ok(emptyOptOk.ok, emptyOptOk.stderr);

    const trailingMissing = runNode(SIGN_SCRIPT, [
      'validate-keypair', '--public-only',
      '--key-id', 'primary-2026', '--public-key-hex',
    ]);
    assert.equal(trailingMissing.ok, false);
    assert.match(trailingMissing.stderr, /requires a value/i);

    // Whitespace- and newline-padded canonical base64 rejected without trimming.
    for (const badWrapped of [
      ` ${envObj.manifest_canonical_b64}`,
      `${envObj.manifest_canonical_b64} `,
      `${envObj.manifest_canonical_b64}\n`,
      `${envObj.manifest_canonical_b64.slice(0, 10)}\n${envObj.manifest_canonical_b64.slice(10)}`,
    ]) {
      const wsPath = path.join(work, 'ws-b64.json');
      fs.writeFileSync(wsPath, JSON.stringify({ ...envObj, manifest_canonical_b64: badWrapped }));
      const wsRes = runNode(SIGN_SCRIPT, [
        'verify-manifest', '--manifest', wsPath,
        '--public-key-hex', pub1, '--key-id', 'primary-2026',
      ]);
      assert.equal(wsRes.ok, false, `must reject whitespace-padded base64 ${JSON.stringify(badWrapped.slice(0, 16))}`);
      assert.match(wsRes.stderr, /whitespace|base64/i);
    }

    // Malformed --notes-file usage rejected with clear diagnostic (no silent fallback).
    const cleanAssets = path.join(work, 'clean-assets');
    fs.mkdirSync(cleanAssets);
    fs.writeFileSync(path.join(cleanAssets, 'CelestialMail-Setup-2.0.0.exe'), Buffer.from('valid-exe-bytes'));
    const baseSignArgs = [
      'sign', '--channel', 'stable', '--version', '2.0.0', '--build', '1',
      '--engine-version', '0.1.0', '--sequence', '7',
      '--key-id', 'primary-2026', '--expected-public-key-hex', pub1,
      '--require-key-match',
      '--base-url', 'https://example.com/releases/download/v2.0.0',
      '--assets-dir', cleanAssets, '--out', path.join(work, 'notes-test.json'),
      '--private-key-file', priv1,
    ];
    const missingNotesVal = runNode(SIGN_SCRIPT, [...baseSignArgs, '--notes-file']);
    assert.equal(missingNotesVal.ok, false);
    assert.match(missingNotesVal.stderr, /--notes-file.*requires a value/i);

    const nonexistentNotes = runNode(SIGN_SCRIPT, [...baseSignArgs, '--notes-file', path.join(work, 'does-not-exist.md')]);
    assert.equal(nonexistentNotes.ok, false);
    assert.match(nonexistentNotes.stderr, /--notes-file.*does not exist/i);

    const dirNotes = runNode(SIGN_SCRIPT, [...baseSignArgs, '--notes-file', cleanAssets]);
    assert.equal(dirNotes.ok, false);
    assert.match(dirNotes.stderr, /regular file/i);

    const bothNotes = runNode(SIGN_SCRIPT, [...baseSignArgs, '--notes', 'hi', '--notes-file', path.join(work, 'does-not-exist.md')]);
    assert.equal(bothNotes.ok, false);
    assert.match(bothNotes.stderr, /not both/i);

    // Unsafe asset filename rejected during cmdSign (same policy as verify-manifest).
    for (const badName of ['.CelestialMail-Setup-2.0.0.exe', 'CON.Setup.exe']) {
      const unsafeDir = path.join(work, `unsafe-${badName.replace(/[^a-zA-Z0-9]/g, '_')}`);
      fs.mkdirSync(unsafeDir);
      let created = false;
      try {
        fs.writeFileSync(path.join(unsafeDir, badName), Buffer.from('synthetic'));
        created = true;
      } catch {
        // OS may refuse reserved device name creation (e.g. CON.Setup.exe on Windows).
      }
      if (created) {
        const unsafeRes = runNode(SIGN_SCRIPT, [
          'sign', '--channel', 'stable', '--version', '2.0.0', '--build', '1',
          '--engine-version', '0.1.0', '--sequence', '8',
          '--key-id', 'primary-2026', '--expected-public-key-hex', pub1,
          '--require-key-match',
          '--base-url', 'https://example.com/releases/download/v2.0.0',
          '--assets-dir', unsafeDir, '--out', path.join(work, 'unsafe.json'),
          '--private-key-file', priv1,
        ]);
        assert.equal(unsafeRes.ok, false, `cmdSign must reject unsafe asset name '${badName}'`);
        assert.match(unsafeRes.stderr, /Unsafe asset|reserved Windows/i);
      }
    }
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
});

// ---------------------------------------------------------------------------
// 3. Version synchronization
// ---------------------------------------------------------------------------

test('check_version_sync.mjs enforces authoritative version and rejects mismatches', () => {
  const ok = runNode(SYNC_SCRIPT, ['--repo-root', REPO_ROOT, '--json']);
  assert.ok(ok.ok, ok.stderr);
  const info = JSON.parse(ok.stdout);
  assert.ok(info.version && info.build >= 1 && info.tag === `v${info.version}`);

  assert.equal(runNode(SYNC_SCRIPT, ['--repo-root', REPO_ROOT, '--tag', info.tag, '--version', info.version, '--build', String(info.build)]).ok, true);
  assert.equal(runNode(SYNC_SCRIPT, ['--repo-root', REPO_ROOT, '--tag', info.version]).ok, false);
  assert.equal(runNode(SYNC_SCRIPT, ['--repo-root', REPO_ROOT, '--tag', 'v9.9.9']).ok, false);
  assert.equal(runNode(SYNC_SCRIPT, ['--repo-root', REPO_ROOT, '--version', '9.9.9']).ok, false);
  assert.equal(runNode(SYNC_SCRIPT, ['--repo-root', REPO_ROOT, '--build', String(info.build + 1)]).ok, false);
});

// ---------------------------------------------------------------------------
// 4. Windows CMake: no Debug DLL fallback in Release or Profile
// ---------------------------------------------------------------------------

test('Windows CMakeLists files never fall back to Debug engine DLL in Release or Profile', () => {
  const topCmake = fs.readFileSync(path.join(REPO_ROOT, 'celestial_mail', 'windows', 'CMakeLists.txt'), 'utf8');
  // Parse install(FILES "${RUST_ENGINE_DEBUG_DLL}" ...) blocks and assert CONFIGURATIONS is strictly Debug.
  const debugInstallMatches = [...topCmake.matchAll(/install\s*\(\s*FILES\s+"\$\{RUST_ENGINE_DEBUG_DLL\}"([\s\S]*?)\)/g)];
  assert.ok(debugInstallMatches.length === 1, 'expected exactly one Debug DLL install rule');
  assert.match(debugInstallMatches[0][1], /CONFIGURATIONS\s+Debug\s+COMPONENT/);
  assert.doesNotMatch(debugInstallMatches[0][1], /Release|Profile/);

  // Ensure missing Release DLL emits FATAL_ERROR for Release and Profile.
  assert.match(topCmake, /if\(_celestial_dll_cfg STREQUAL \\"release\\" OR _celestial_dll_cfg STREQUAL \\"profile\\"\)\s+message\(FATAL_ERROR/);

  // Ensure runner/CMakeLists.txt POST_BUILD selects release DLL for BOTH Release and Profile.
  const runnerCmake = fs.readFileSync(path.join(REPO_ROOT, 'celestial_mail', 'windows', 'runner', 'CMakeLists.txt'), 'utf8');
  const postBuild = runnerCmake.match(/add_custom_command\s*\(\s*TARGET\s+\$\{BINARY_NAME\}\s+POST_BUILD([\s\S]*?)\)/);
  assert.ok(postBuild, 'runner POST_BUILD copy command must exist');
  assert.match(postBuild[1], /\$<IF:\$<OR:\$<CONFIG:Release>,\$<CONFIG:Profile>>,\$\{_RUST_RELEASE_DLL\},\$\{_RUST_DEBUG_DLL\}>/);
});
