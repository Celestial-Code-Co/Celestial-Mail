#!/usr/bin/env node
/**
 * Authoritative version & build-number synchronization checker for Celestial Mail.
 *
 * Single source of truth: `celestial_mail/pubspec.yaml` (`version: <semver>+<build>`).
 * Verifies exact agreement with:
 *   - `rust/src/updates/manifest.rs` (`APP_VERSION`, `APP_BUILD_NUMBER`)
 *   - `packaging/windows/CelestialMail.iss` (`MyAppVersion`, `MyAppFullVersion`)
 *   - `rust/Cargo.toml` (`version` = valid SemVer engine version)
 * Optionally validates release tags (`--tag v<ver>`) or manual dispatch overrides
 * (`--version <ver>`, `--build <uint>`), and can write GitHub Actions outputs.
 */

import fs from 'node:fs';
import path from 'node:path';

const SEMVER_RE = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-((0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*)(\.(0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*))*))?(\+([0-9a-zA-Z-]+(\.[0-9a-zA-Z-]+)*))?$/;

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

function readPubspecVersion(repoRoot) {
  const p = path.join(repoRoot, 'celestial_mail', 'pubspec.yaml');
  const raw = fs.readFileSync(p, 'utf8');
  const match = raw.match(/^version:\s*([^\r\n#]+)$/m);
  if (!match) {
    throw new Error('Missing `version:` field in celestial_mail/pubspec.yaml.');
  }
  const full = match[1].trim();
  const plusIdx = full.indexOf('+');
  if (plusIdx === -1) {
    throw new Error(`celestial_mail/pubspec.yaml version '${full}' must include '+<build_number>'.`);
  }
  const version = full.slice(0, plusIdx).trim();
  const buildStr = full.slice(plusIdx + 1).trim();
  if (!version || version.length > 64 || !SEMVER_RE.test(version)) {
    throw new Error(`Invalid SemVer app version '${version}' in celestial_mail/pubspec.yaml.`);
  }
  if (!/^[1-9][0-9]*$/.test(buildStr)) {
    throw new Error(`Invalid app build number '${buildStr}' in celestial_mail/pubspec.yaml; expected a positive integer.`);
  }
  const build = Number(buildStr);
  if (!Number.isSafeInteger(build)) {
    throw new Error(`App build number '${buildStr}' overflows safe integer range.`);
  }
  return { version, build, buildStr, full };
}

function readManifestRsVersion(repoRoot) {
  const p = path.join(repoRoot, 'rust', 'src', 'updates', 'manifest.rs');
  const raw = fs.readFileSync(p, 'utf8');
  const verMatch = raw.match(/pub const APP_VERSION:\s*&str\s*=\s*"([^"]+)";/);
  const buildMatch = raw.match(/pub const APP_BUILD_NUMBER:\s*u64\s*=\s*([0-9_]+);/);
  if (!verMatch) {
    throw new Error('Could not find `pub const APP_VERSION` in rust/src/updates/manifest.rs.');
  }
  if (!buildMatch) {
    throw new Error('Could not find `pub const APP_BUILD_NUMBER` in rust/src/updates/manifest.rs.');
  }
  const version = verMatch[1].trim();
  const buildStr = buildMatch[1].replace(/_/g, '');
  if (!/^[1-9][0-9]*$/.test(buildStr)) {
    throw new Error(`Invalid APP_BUILD_NUMBER '${buildStr}' in rust/src/updates/manifest.rs.`);
  }
  return { version, build: Number(buildStr), buildStr };
}

function readInnoVersion(repoRoot) {
  const p = path.join(repoRoot, 'packaging', 'windows', 'CelestialMail.iss');
  const raw = fs.readFileSync(p, 'utf8');
  const verMatch = raw.match(/^#define\s+MyAppVersion\s+"([^"]+)"/m);
  const fullMatch = raw.match(/^#define\s+MyAppFullVersion\s+"([^"]+)"/m);
  if (!verMatch || !fullMatch) {
    throw new Error('Could not find MyAppVersion / MyAppFullVersion in packaging/windows/CelestialMail.iss.');
  }
  return { version: verMatch[1].trim(), fullVersion: fullMatch[1].trim() };
}

function readEngineVersion(repoRoot) {
  const p = path.join(repoRoot, 'rust', 'Cargo.toml');
  const raw = fs.readFileSync(p, 'utf8');
  const match = raw.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match) {
    throw new Error('Could not find package `version` in rust/Cargo.toml.');
  }
  const ver = match[1].trim();
  if (!ver || ver.length > 64 || !SEMVER_RE.test(ver)) {
    throw new Error(`Invalid Rust engine SemVer version '${ver}' in rust/Cargo.toml.`);
  }
  return ver;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const repoRoot = path.resolve(String(args['repo-root'] || '.'));
  const pubspec = readPubspecVersion(repoRoot);
  const manifestRs = readManifestRsVersion(repoRoot);
  const inno = readInnoVersion(repoRoot);
  const engineVersion = readEngineVersion(repoRoot);

  if (manifestRs.version !== pubspec.version) {
    throw new Error(
      `Version mismatch: rust/src/updates/manifest.rs APP_VERSION ('${manifestRs.version}') != celestial_mail/pubspec.yaml ('${pubspec.version}').`,
    );
  }
  if (manifestRs.build !== pubspec.build) {
    throw new Error(
      `Build-number mismatch: rust/src/updates/manifest.rs APP_BUILD_NUMBER (${manifestRs.build}) != celestial_mail/pubspec.yaml (${pubspec.build}).`,
    );
  }

  // Inno Setup VersionInfoVersion requires numeric core X.Y.Z.B (strip any SemVer prerelease suffix).
  const coreVersion = pubspec.version.split('-')[0];
  const expectedInnoFull = `${coreVersion}.${pubspec.build}`;
  if (inno.version !== pubspec.version) {
    throw new Error(
      `Version mismatch: packaging/windows/CelestialMail.iss MyAppVersion ('${inno.version}') != celestial_mail/pubspec.yaml ('${pubspec.version}').`,
    );
  }
  if (inno.fullVersion !== expectedInnoFull) {
    throw new Error(
      `Build-number mismatch: packaging/windows/CelestialMail.iss MyAppFullVersion ('${inno.fullVersion}') != expected '${expectedInnoFull}'.`,
    );
  }

  let resolvedVersion = pubspec.version;
  let resolvedBuild = pubspec.build;
  let resolvedTag = `v${resolvedVersion}`;

  if (args.tag && args.tag !== true) {
    const tag = String(args.tag).trim();
    if (!tag.startsWith('v')) {
      throw new Error(`Release tag '${tag}' must start with 'v'.`);
    }
    const tagVer = tag.slice(1);
    if (!tagVer || tagVer.length > 64 || !SEMVER_RE.test(tagVer)) {
      throw new Error(`Release tag '${tag}' does not contain a valid SemVer version.`);
    }
    if (tagVer !== pubspec.version) {
      throw new Error(
        `Release tag '${tag}' does not match authoritative app version '${pubspec.version}' in celestial_mail/pubspec.yaml. Update pubspec.yaml, manifest.rs, and CelestialMail.iss before tagging.`,
      );
    }
    resolvedTag = tag;
  }

  if (args.version && args.version !== true && String(args.version).trim() !== '') {
    const inputVer = String(args.version).trim().replace(/^v/, '');
    if (!inputVer || inputVer.length > 64 || !SEMVER_RE.test(inputVer)) {
      throw new Error(`Invalid requested version '${inputVer}'.`);
    }
    if (inputVer !== pubspec.version) {
      throw new Error(
        `Requested version '${inputVer}' does not match authoritative app version '${pubspec.version}' in celestial_mail/pubspec.yaml. Refusing to build mismatched binary and manifest.`,
      );
    }
  }

  if (args.build !== undefined && args.build !== true && String(args.build).trim() !== '') {
    const inputBuildStr = String(args.build).trim();
    if (!/^[1-9][0-9]*$/.test(inputBuildStr)) {
      throw new Error(`Invalid requested build_number '${inputBuildStr}'; expected a positive integer.`);
    }
    const inputBuild = Number(inputBuildStr);
    if (inputBuild !== pubspec.build) {
      throw new Error(
        `Requested build_number (${inputBuild}) does not match authoritative app build number (${pubspec.build}) in celestial_mail/pubspec.yaml. Refusing to build mismatched binary and manifest.`,
      );
    }
  }

  if (args['github-output'] && args['github-output'] !== true) {
    const outPath = String(args['github-output']);
    const lines = [
      `tag=${resolvedTag}`,
      `version=${resolvedVersion}`,
      `core_version=${coreVersion}`,
      `build=${resolvedBuild}`,
      `engine_version=${engineVersion}`,
    ];
    fs.appendFileSync(outPath, `${lines.join('\n')}\n`, 'utf8');
  }

  if (args.json) {
    console.log(
      JSON.stringify({
        tag: resolvedTag,
        version: resolvedVersion,
        core_version: coreVersion,
        build: resolvedBuild,
        engine_version: engineVersion,
      }),
    );
  } else {
    console.log(
      `Version sync OK: app=${resolvedVersion}+${resolvedBuild} (tag=${resolvedTag}, inno=${inno.fullVersion}, engine=${engineVersion}).`,
    );
  }
}

try {
  main();
} catch (err) {
  console.error(`::error::${err.message}`);
  process.exit(1);
}
