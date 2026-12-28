// Puts a published release on the list of files that the website mirrors:
//   node scripts/approve.mjs 0.1.4 DIR
// DIR holds the files of the release, downloaded from GitHub. Every file must have the size and
// checksum that GitHub records, SHA256SUMS must agree, and GitHub's proof of the build must hold.
//   node scripts/approve.mjs --check DIR   does the same for the newest release on the list.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const REPO = 'coimstark/thoptera';
const LIST = new URL('../public/downloads/approved.json', import.meta.url);
/** The newest releases that the mirror keeps. Older ones stay on GitHub. */
const KEEP = 2;

const gh = (...args) => execFileSync('gh', args, { encoding: 'utf8', maxBuffer: 1 << 26 });
const fail = (text) => {
  console.error(text);
  process.exit(1);
};
const digest = async (path) => {
  const sum = createHash('sha256');
  for await (const part of createReadStream(path)) sum.update(part);
  return sum.digest('hex');
};

const [first, dir] = process.argv.slice(2);
if (!first || !dir) fail('approve.mjs VERSION|--check DIR');
const list = existsSync(LIST) ? JSON.parse(readFileSync(LIST, 'utf8')) : [];
const check = first === '--check';
const version = check ? list[0].version : first;
if (!/^\d+\.\d+\.\d+$/.test(version)) fail(`${version} is not a version`);

const release = JSON.parse(gh('release', 'view', `v${version}`, '--repo', REPO, '--json', 'assets,isDraft'));
if (release.isDraft) fail(`v${version} is not published`);
const sums = new Map(
  readFileSync(join(dir, 'SHA256SUMS'), 'utf8').trim().split('\n').map((line) => line.split(/\s+\*?/).reverse()),
);
const files = [];
for (const asset of release.assets.toSorted((a, b) => a.name.localeCompare(b.name))) {
  const path = join(dir, asset.name);
  if (!existsSync(path)) fail(`${asset.name} is not in ${dir}`);
  const sha256 = await digest(path);
  if (asset.digest !== `sha256:${sha256}`) fail(`${asset.name} is not the file on GitHub`);
  const product = asset.name.startsWith('thoptera');
  if (product && sums.get(asset.name) !== sha256) fail(`SHA256SUMS does not list ${asset.name} with its checksum`);
  if (product) gh('attestation', 'verify', path, '--repo', REPO);
  files.push({ name: asset.name, size: asset.size, sha256 });
  console.log(`${asset.name}: checked`);
}
if (files.filter((file) => file.name.startsWith('thoptera')).length !== sums.size) fail('SHA256SUMS lists other files');

if (check) {
  const listed = list[0].files.map(({ name, size, sha256 }) => ({ name, size, sha256 }));
  if (JSON.stringify(listed) !== JSON.stringify(files)) fail(`The list differs from the release ${version}`);
} else {
  const next = [{ version, files }, ...list.filter((entry) => entry.version !== version)].slice(0, KEEP);
  writeFileSync(LIST, `${JSON.stringify(next, null, 2)}\n`);
}
