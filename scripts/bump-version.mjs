#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const checkOnly = args.includes("--check");
const targetVersion = args.find((a) => !a.startsWith("-"));

const semverRe = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

const files = {
  pkg: path.join(root, "package.json"),
  tauri: path.join(root, "src-tauri/tauri.conf.json"),
  cargo: path.join(root, "src-tauri/Cargo.toml"),
  web: path.join(root, "web/index.html"),
};

function readCargoPackageVersion(text) {
  const m = text.match(/(\[package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m);
  return m ? m[2] : null;
}

function writeCargoPackageVersion(text, version) {
  const re = /(\[package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m;
  if (!re.test(text)) {
    throw new Error("Could not find [package] version in src-tauri/Cargo.toml");
  }
  return text.replace(re, `$1${version}$3`);
}

function readWebVersions(text) {
  const found = [];
  const metaMatch = text.match(/<meta\s+name="omni-version"\s+content="([^"]+)"\s*\/?>/);
  if (metaMatch) found.push(["meta[name=omni-version]", metaMatch[1]]);
  for (const m of text.matchAll(/<span\s+data-omni-version>([^<]+)<\/span>/g)) {
    found.push(["span[data-omni-version]", m[1]]);
  }
  const ctaMatch = text.match(/data-i18n="hero\.cta">Download v([^<]+)</);
  if (ctaMatch) found.push(["hero.cta", ctaMatch[1]]);
  return found;
}

function writeWebVersions(text, version) {
  let out = text.replace(
    /(<meta\s+name="omni-version"\s+content=")([^"]+)(")/g,
    `$1${version}$3`
  );
  out = out.replace(
    /(<span\s+data-omni-version>)([^<]+)(<\/span>)/g,
    `$1${version}$3`
  );
  out = out.replace(
    /(data-i18n="hero\.cta">Download v)([^<]+)(<)/g,
    `$1${version}$3`
  );
  return out;
}

const pkgJson = JSON.parse(fs.readFileSync(files.pkg, "utf8"));
const tauriJson = JSON.parse(fs.readFileSync(files.tauri, "utf8"));
const cargoText = fs.readFileSync(files.cargo, "utf8");
const webText = fs.readFileSync(files.web, "utf8");

if (checkOnly || !targetVersion) {
  const expected = pkgJson.version;
  const issues = [];
  if (tauriJson.version !== expected) {
    issues.push(`src-tauri/tauri.conf.json: ${tauriJson.version} != ${expected}`);
  }
  const cargoVer = readCargoPackageVersion(cargoText);
  if (cargoVer !== expected) {
    issues.push(`src-tauri/Cargo.toml: ${cargoVer} != ${expected}`);
  }
  const webVers = readWebVersions(webText);
  if (webVers.length === 0) {
    issues.push("web/index.html: no version markers found");
  }
  for (const [label, val] of webVers) {
    if (val !== expected) {
      issues.push(`web/index.html (${label}): ${val} != ${expected}`);
    }
  }

  if (issues.length > 0) {
    console.error("Version mismatch detected:");
    for (const i of issues) console.error(`  - ${i}`);
    process.exit(1);
  }
  console.log(`All version markers match v${expected} (package.json, tauri.conf.json, Cargo.toml, web/index.html).`);
  process.exit(0);
}

if (!semverRe.test(targetVersion)) {
  console.error(`Invalid semver version: "${targetVersion}"`);
  process.exit(1);
}

pkgJson.version = targetVersion;
tauriJson.version = targetVersion;
fs.writeFileSync(files.pkg, JSON.stringify(pkgJson, null, 2) + "\n", "utf8");
fs.writeFileSync(files.tauri, JSON.stringify(tauriJson, null, 2) + "\n", "utf8");
fs.writeFileSync(files.cargo, writeCargoPackageVersion(cargoText, targetVersion), "utf8");
fs.writeFileSync(files.web, writeWebVersions(webText, targetVersion), "utf8");

const appJsPath = path.join(root, "web/app.js");
if (fs.existsSync(appJsPath)) {
  const appJs = fs.readFileSync(appJsPath, "utf8");
  const nextJs = appJs
    .replace(/("hero\.cta":\s*"Download v)([^"]+)(")/g, `$1${targetVersion}$3`)
    .replace(/("hero\.cta":\s*"Tải v)([^"]+)(")/g, `$1${targetVersion}$3`);
  fs.writeFileSync(appJsPath, nextJs, "utf8");
}

console.log(`Updated Omni Music version to ${targetVersion} across package.json, tauri.conf.json, Cargo.toml, web/index.html, and web/app.js.`);
