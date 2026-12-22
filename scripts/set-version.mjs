#!/usr/bin/env node
// Set the version everywhere it is written (docs/release.md):
//   Cargo.toml ([workspace.package]), app/src-tauri/tauri.conf.json, app/package.json,
//   app/package-lock.json, and the workspace crates in Cargo.lock.
// Usage: node scripts/set-version.mjs 0.2.0      (or: cd app && npm run version:set -- 0.2.0)
//        node scripts/set-version.mjs --check v0.2.0   (exit 1 unless every file has 0.2.0)
import { readFileSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const args = process.argv.slice(2);
const check = args[0] === '--check';
const version = (check ? args[1] : args[0])?.replace(/^v/, '');
if (!version || !/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
  console.error('usage: set-version.mjs <x.y.z> | --check <vX.Y.Z>');
  process.exit(2);
}

const files = {
  cargo: join(root, 'Cargo.toml'),
  tauri: join(root, 'app/src-tauri/tauri.conf.json'),
  pkg: join(root, 'app/package.json'),
  lock: join(root, 'app/package-lock.json'),
};
const read = (p) => readFileSync(p, 'utf8');
const cargoRe = /(\[workspace\.package\][^[]*?\nversion\s*=\s*")([^"]+)(")/;

function current() {
  const json = (p) => JSON.parse(read(p));
  const lock = json(files.lock);
  return {
    'Cargo.toml': read(files.cargo).match(cargoRe)?.[2],
    'tauri.conf.json': json(files.tauri).version,
    'package.json': json(files.pkg).version,
    'package-lock.json': lock.version === lock.packages?.['']?.version ? lock.version : `${lock.version} / ${lock.packages?.['']?.version}`,
  };
}

if (check) {
  const found = current();
  const bad = Object.entries(found).filter(([, v]) => v !== version);
  for (const [f, v] of Object.entries(found)) console.log(`${v === version ? 'ok ' : 'NG '} ${f}: ${v}`);
  if (bad.length) {
    console.error(`version ${version} expected (run: node scripts/set-version.mjs ${version})`);
    process.exit(1);
  }
  process.exit(0);
}

// Cargo.toml: only the [workspace.package] version
const cargo = read(files.cargo);
if (!cargoRe.test(cargo)) throw new Error('no version in [workspace.package] of Cargo.toml');
writeFileSync(files.cargo, cargo.replace(cargoRe, `$1${version}$3`));

// JSON files, keeping their layout (2-space indent, trailing newline)
const editJson = (p, f) => {
  const j = JSON.parse(read(p));
  f(j);
  writeFileSync(p, `${JSON.stringify(j, null, 2)}\n`);
};
editJson(files.tauri, (j) => { j.version = version; });
editJson(files.pkg, (j) => { j.version = version; });
editJson(files.lock, (j) => { j.version = version; j.packages[''].version = version; });

// Cargo.lock: the workspace crates take the new version
execFileSync('cargo', ['update', '--workspace', '--offline'], { cwd: root, stdio: 'inherit' });

for (const [f, v] of Object.entries(current())) console.log(`${f}: ${v}`);
