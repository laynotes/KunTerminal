// Exercise the real CLI in an isolated workspace. The project's private key
// and published client key are never used by these fixtures.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash, createPublicKey, verify } from 'node:crypto';
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync,
  rmSync, statSync, truncateSync, unlinkSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'kun-release-'));
  t.after(() => rmSync(root, {recursive: true}));
  const workspace = join(root, 'project');
  const output = join(workspace, 'assets');
  const keys = join(root, 'keys');
  for (const folder of ['scripts', 'src', 'packaging', 'crates/kun-core/src', 'assets']) {
    mkdirSync(join(workspace, folder), {recursive: true});
  }
  copyFileSync(new URL('./release.mjs', import.meta.url), join(workspace, 'scripts/release.mjs'));
  writeFileSync(join(workspace, 'Cargo.toml'), '[package]\nname="kun-gpui"\nversion="1.2.3"\nedition="2024"\n');
  writeFileSync(join(workspace, 'Cargo.lock'), 'version=4\n[[package]]\nname="kun-gpui"\nversion="1.2.3"\n');
  writeFileSync(join(workspace, 'src/main.rs'), 'fn main() {}');
  writeFileSync(join(workspace, 'crates/kun-core/src/daemon.rs'), 'pub const PROTOCOL_VERSION: u16 = 5;\n');
  const { KUN_UPDATE_PRIVATE_KEY, KUN_UPDATE_PUBLIC_KEY, KUN_RELEASE_NOTES, ...env } = process.env;
  function run(args, error = null) {
    const result = spawnSync(process.execPath, ['scripts/release.mjs', ...args],
      {cwd: workspace, encoding: 'utf8', env});
    if (error) {
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, error);
    } else {
      assert.equal(result.status, 0, result.stderr);
    }
    return result.stdout;
  }
  run(['keygen', keys]);
  const pub = readFileSync(join(keys, 'public-key.txt'), 'utf8').trim();
  const pinned = join(workspace, 'packaging/update-public-key.txt');
  writeFileSync(pinned, pub);
  const key = createPublicKey({key: {kty: 'OKP', crv: 'Ed25519', x: Buffer.from(pub, 'base64').toString('base64url')}, format: 'jwk'});
  env.KUN_UPDATE_PRIVATE_KEY = readFileSync(join(keys, 'private-key.txt'), 'utf8');
  const assets = [
    'KunTerminal-1.2.3-arm64.app.zip', 'KunTerminal-1.2.3-arm64.dmg', 'KunTerminal-1.2.3-arm64.pkg',
    'KunTerminal-1.2.3-x86_64.app.zip', 'KunTerminal-1.2.3-x86_64.dmg', 'KunTerminal-1.2.3-x86_64.pkg',
    'KunTerminal_1.2.3_x64-setup.exe', 'KunTerminal-1.2.3-windows-x64.zip',
    'KunTerminal_1.2.3_x86_64.AppImage', 'KunTerminal_1.2.3_amd64.deb',
  ];
  for (const name of assets) writeFileSync(join(output, name), 'test package ' + name);
  return {run, workspace, output, assets, env, keys, key, pinned};
}

test('production version and key have to match the checked-out app', t => {
  const {run, workspace, env, keys, pinned} = fixture(t);
  run(['keygen', keys], /EEXIST/);
  run(['keygen', join(workspace, 'private')], /outside the repository/);
  assert.equal(statSync(join(keys, 'private-key.txt')).mode & 0o077, 0);
  assert.equal(run(['version', 'v1.2.3']).trim(), '1.2.3');
  run(['version', 'v1.2.4'], /Release tag must be/);
  run(['check-key']);
  env.KUN_UPDATE_PUBLIC_KEY = 'override';
  run(['check-key'], /differs/);
  delete env.KUN_UPDATE_PUBLIC_KEY;
  writeFileSync(pinned, 'mismatch');
  run(['check-key'], /does not match/);
  delete env.KUN_UPDATE_PRIVATE_KEY;
  run(['check-key'], /Missing KUN_UPDATE_PRIVATE_KEY/);
});

test('four packages, exact manifest bytes and all release assets verify', t => {
  const {run, output, env, key} = fixture(t);
  env.KUN_RELEASE_NOTES = '改进更新体验\nSecond line';
  const read = name => readFileSync(join(output, name));
  run(['check-assets', output]);
  assert(!existsSync(join(output, 'latest.json')));
  run(['manifest', output]);
  const message = read('latest.json');
  const signature = Buffer.from(read('latest.json.sig').toString().trim(), 'base64');
  assert(verify(null, message, key, signature));
  assert(!verify(null, message.subarray(0, -1), key, signature));
  const manifest = JSON.parse(message);
  assert.equal(manifest.version, '1.2.3');
  assert.equal(manifest.daemon_protocol, 5);
  assert.equal(manifest.notes, env.KUN_RELEASE_NOTES);
  assert(Date.parse(manifest.pub_date) > 0);
  const formats = {'macos-aarch64':'app-zip', 'macos-x86_64':'app-zip', 'windows-x86_64':'nsis', 'linux-x86_64':'appimage'};
  assert.deepEqual(Object.keys(manifest.platforms), Object.keys(formats));
  for (const [target, item] of Object.entries(manifest.platforms)) {
    assert.equal(item.format, formats[target]);
    assert.match(item.url, /^https:\/\/github\.com\/laynotes\/KunTerminal\/releases\/download\/v1\.2\.3\/[a-zA-Z0-9_.+-]+$/);
    const file = item.url.split('/').pop();
    const bytes = read(file);
    assert.equal(item.size, bytes.length);
    assert.equal(createHash('sha256').update(bytes).digest('hex'), item.sha256);
    assert.equal(read(file + '.sig').toString().trim(), item.signature);
    assert(verify(null, bytes, key, Buffer.from(item.signature, 'base64')));
  }
  const lines = read('SHA256SUMS').toString().trim().split('\n');
  assert.equal(lines.length, readdirSync(output).length - 1);
  for (const line of lines) {
    const [hash, file] = line.split('  ');
    assert.equal(createHash('sha256').update(read(file)).digest('hex'), hash);
  }
  run(['manifest', output], /Unexpected release file/);
});

test('the full matrix fails closed, and an explicit local platform can be signed alone', t => {
  const {run, output, assets} = fixture(t);
  unlinkSync(join(output, assets[9]));
  run(['manifest', output], /ENOENT/);
  assert(!existsSync(join(output, 'latest.json')));
  run(['manifest', output, '--platform', 'macos-aarch64']);
  const manifest = JSON.parse(readFileSync(join(output, 'latest.json')));
  assert.deepEqual(Object.keys(manifest.platforms), ['macos-aarch64']);
});

test('check the updater download size limit before reading a large package', t => {
  const {run, output, assets} = fixture(t);
  truncateSync(join(output, assets[0]), 256 * 1024 * 1024 + 1);
  run(['manifest', output], /exceeds 256 MiB/);
  assert(!existsSync(join(output, 'latest.json')));
});
