#!/usr/bin/env node
// Sign the update packages and write latest.json, which the installed apps read (ADR 0021).
// Run by the release workflow; the key is taken from TAURI_SIGNING_PRIVATE_KEY.
// Usage: node scripts/make-latest-json.mjs --tag v1.2.3 [--pubkey <file>] [--out latest.json] [--base-url <url>] <folder>
// <folder> has one *_universal.app.tar.gz and one *_x64-setup.exe, named as in the release.
// Every signature is checked against the public key the apps have (tauri.conf.json, or --pubkey).
import { execFileSync } from 'node:child_process';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const { values: opt, positionals: [folder] } = parseArgs({
  allowPositionals: true,
  options: { tag: { type: 'string' }, pubkey: { type: 'string' }, out: { type: 'string', default: 'latest.json' }, 'base-url': { type: 'string' } },
});
if (!folder || !/^v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(opt.tag ?? '')) {
  console.error('usage: make-latest-json.mjs --tag <vX.Y.Z> [--pubkey <file>] [--out <file>] [--base-url <url>] <folder>');
  process.exit(2);
}
const version = opt.tag.slice(1);
const base = opt['base-url'] ?? `https://github.com/hisaboh/hdr-jpeg-tuner/releases/download/${opt.tag}`;

// minisign: base64 of a text whose second line is base64 of 2 bytes algorithm, 8 bytes key id, then the key / signature
const lines = (b64) => Buffer.from(b64, 'base64').toString().split('\n');
const pub = Buffer.from(lines(opt.pubkey ? readFileSync(opt.pubkey, 'utf8')
  : JSON.parse(readFileSync(join(root, 'app/src-tauri/tauri.conf.json'), 'utf8')).plugins.updater.pubkey)[1], 'base64');
const pubkey = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), pub.subarray(10)]), format: 'der', type: 'spki' });

function sign(end) {
  const found = readdirSync(folder).filter((f) => f.endsWith(end));
  if (found.length !== 1) throw new Error(`one *${end} expected in ${folder}, found ${found.length}`);
  const file = resolve(folder, found[0]);
  execFileSync('npx', ['tauri', 'signer', 'sign', '--app-version', version, file], { cwd: join(root, 'app'), stdio: ['ignore', 'ignore', 'inherit'] });
  const signature = readFileSync(`${file}.sig`, 'utf8').trim();

  const [, sigLine, comment] = lines(signature);
  const sig = Buffer.from(sigLine, 'base64');
  if (!sig.subarray(2, 10).equals(pub.subarray(2, 10))) throw new Error('signed with another key than the one the apps have');
  const hash = createHash('blake2b512').update(readFileSync(file)).digest();
  if (sig.subarray(0, 2).toString() !== 'ED' || !verify(null, hash, pubkey, sig.subarray(10))) throw new Error(`bad signature of ${found[0]}`);
  if (!comment.split(/\s+/).includes(`version:${version}`)) throw new Error(`no version ${version} in the signature: ${comment}`);
  return { signature, url: `${base}/${encodeURIComponent(found[0])}` };
}

const mac = sign('_universal.app.tar.gz');
const platforms = { 'darwin-aarch64': mac, 'darwin-x86_64': mac, 'windows-x86_64': sign('_x64-setup.exe') };
writeFileSync(opt.out, `${JSON.stringify({ version, notes: '', pub_date: new Date().toISOString(), platforms }, null, 2)}\n`);
for (const [p, { url }] of Object.entries(platforms)) console.log(`${version} ${p}: ${url}`);
