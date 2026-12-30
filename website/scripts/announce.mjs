// Writes the signed information that tells installed apps about the newest release:
//   node scripts/announce.mjs KEYFILE
// It names only what users can get at that moment: the release is published, its files have the
// approved size and checksum on GitHub, and the mirror serves them. A file that is held on the
// list is left out, and so is its platform. Signing needs `minisign` and the secret key, which
// the workflow "Update information" has.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const REPO = 'coimstark/thoptera';
const SITE = 'https://thoptera.coim.uk';
const OUT = new URL('../public/updates/latest.json', import.meta.url);
const PUBLIC_KEY = new URL('../../src/update/public.key', import.meta.url).pathname;
/** Renewed every month, so a server that is stuck is noticed. */
const DAYS = 90;
const KINDS = [
  [/-macos-arm64\.dmg$/, 'macos', 'aarch64', 'dmg'],
  [/-macos-x86_64\.dmg$/, 'macos', 'x86_64', 'dmg'],
  [/-windows-x86_64-setup\.exe$/, 'windows', 'x86_64', 'installer'],
  [/-windows-x86_64\.zip$/, 'windows', 'x86_64', 'zip'],
  [/-linux-x86_64\.tar\.gz$/, 'linux', 'x86_64', 'tar-gz'],
  [/-linux-aarch64\.tar\.gz$/, 'linux', 'aarch64', 'tar-gz'],
  [/_amd64\.deb$/, 'linux', 'x86_64', 'deb'],
  [/_arm64\.deb$/, 'linux', 'aarch64', 'deb'],
];

const fail = (text) => {
  console.error(text);
  process.exit(1);
};
const [key] = process.argv.slice(2);
if (!key) fail('announce.mjs KEYFILE');

const list = JSON.parse(readFileSync(new URL('../public/downloads/approved.json', import.meta.url), 'utf8'));
const { version, files } = list[0];
const release = JSON.parse(
  execFileSync('gh', ['release', 'view', `v${version}`, '--repo', REPO, '--json', 'assets,isDraft,body'], {
    encoding: 'utf8',
  }),
);
if (release.isDraft) fail(`v${version} is not published`);
const digests = new Map(release.assets.map((asset) => [asset.name, `${asset.digest} ${asset.size}`]));

const artifacts = [];
for (const file of files.filter((file) => !file.held)) {
  const kind = KINDS.find(([form]) => form.test(file.name));
  if (!kind) continue;
  if (digests.get(file.name) !== `sha256:${file.sha256} ${file.size}`) fail(`${file.name} differs from GitHub`);
  const answer = await fetch(`${SITE}/downloads/v${version}/${file.name}`, { method: 'HEAD' });
  const size = Number(answer.headers.get('content-length'));
  if (!answer.ok || size !== file.size) fail(`The mirror answers ${answer.status} with ${size} bytes for ${file.name}`);
  const [, platform, arch, form] = kind;
  artifacts.push({ platform, arch, kind: form, name: file.name, size: file.size, sha256: file.sha256 });
}
if (!artifacts.length) fail('No file can be offered');

const now = new Date();
const manifest = JSON.stringify({
  schema: 1,
  channel: 'preview',
  version,
  issued: now.toISOString(),
  expires: new Date(now.getTime() + DAYS * 86_400_000).toISOString(),
  notes: release.body,
  artifacts,
});
const work = mkdtempSync(join(tmpdir(), 'announce-'));
const text = join(work, 'manifest.json');
writeFileSync(text, manifest);
const minisign = (...args) => execFileSync('minisign', args, { stdio: ['ignore', 'inherit', 'inherit'] });
minisign('-S', '-W', '-s', key, '-m', text, '-t', `Thoptera ${version}`);
minisign('-V', '-p', PUBLIC_KEY, '-m', text);
mkdirSync(new URL('.', OUT), { recursive: true });
writeFileSync(OUT, `${JSON.stringify({ manifest, signature: readFileSync(`${text}.minisig`, 'utf8') })}\n`);
console.log(`${version}: ${artifacts.map((a) => a.name).join(', ')}`);
