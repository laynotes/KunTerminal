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
import { preflight, publish, releaseTarget } from './github-release.mjs';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'kun-release-'));
  t.after(() => rmSync(root, {recursive: true}));
  const workspace = join(root, 'project');
  const output = join(workspace, 'assets');
  const keys = join(root, 'keys');
  for (const folder of ['scripts', 'src', 'packaging', 'crates/kun-core/src', 'assets']) {
    mkdirSync(join(workspace, folder), {recursive: true});
  }
  for (const script of ['release.mjs', 'release-version.mjs']) {
    copyFileSync(new URL(script, import.meta.url), join(workspace, 'scripts', script));
  }
  writeFileSync(join(workspace, 'packaging/release-notes.md'), '中文更新说明\n');
  writeFileSync(join(workspace, 'packaging/release-notes.en.md'), 'English release notes\n');
  writeFileSync(join(workspace, 'Cargo.toml'), '[package]\nname="kun-gpui"\nversion="1.2.3"\nedition="2024"\n');
  writeFileSync(join(workspace, 'Cargo.lock'), 'version=4\n[[package]]\nname="kun-gpui"\nversion="1.2.3"\n');
  writeFileSync(join(workspace, 'src/main.rs'), 'fn main() {}');
  writeFileSync(join(workspace, 'crates/kun-core/src/daemon.rs'), 'pub const PROTOCOL_VERSION: u16 = 5;\n');
  const { KUN_UPDATE_PRIVATE_KEY, KUN_UPDATE_PUBLIC_KEY, KUN_RELEASE_NOTES, KUN_RELEASE_NOTES_EN,
    KUN_ADHOC_RELEASE, KUN_RELEASE_TARGETS, ...env } = process.env;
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
    'KunTerminal_1.2.3_aarch64.AppImage', 'KunTerminal_1.2.3_arm64.deb',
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
  env.KUN_RELEASE_NOTES_EN = 'Improved updates\nSecond line';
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
  assert.equal(manifest.notes_en, env.KUN_RELEASE_NOTES_EN);
  assert(Date.parse(manifest.pub_date) > 0);
  const formats = {'macos-aarch64':'app-zip', 'macos-x86_64':'app-zip', 'windows-x86_64':'nsis', 'linux-x86_64':'appimage', 'linux-aarch64':'appimage'};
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

test('a restricted target set signs only active platforms and publishes the matching assets', t => {
  const files = fixture(t);
  files.env.KUN_ADHOC_RELEASE = 'true';
  files.env.KUN_RELEASE_TARGETS = 'macos-aarch64,windows-x86_64';
  // Assemble downloads only artifacts produced by the active targets.
  const subset = mkdtempSync(join(tmpdir(), 'kun-release-subset-'));
  t.after(() => rmSync(subset, {recursive: true}));
  const active = [
    'KunTerminal-1.2.3-arm64.app.zip', 'KunTerminal-1.2.3-arm64.dmg', 'KunTerminal-1.2.3-arm64.pkg',
    'KunTerminal_1.2.3_x64-setup.exe', 'KunTerminal-1.2.3-windows-x64.zip',
  ];
  for (const name of active) copyFileSync(join(files.output, name), join(subset, name));
  files.run(['check-assets', subset]);
  files.run(['manifest', subset]);
  const feed = JSON.parse(readFileSync(join(subset, 'latest.json')));
  assert.deepEqual(Object.keys(feed.platforms), ['macos-aarch64', 'windows-x86_64']);
  // Assets belonging to disabled targets must be rejected.
  writeFileSync(join(subset, 'KunTerminal_1.2.3_amd64.deb'), 'unexpected');
  files.run(['check-assets', subset], /Unexpected release file/);
  unlinkSync(join(subset, 'KunTerminal_1.2.3_amd64.deb'));
  files.env.KUN_RELEASE_TARGETS = 'unknown-target';
  files.run(['check-assets', subset], /Unknown release target/);

  const {run, state} = github();
  publish(releaseTarget(manual), subset, run);
  assert.equal(state.draft.assets.length, 10);
  assert.equal(state.publication.make_latest, 'true');
});

test('check the updater download size limit before reading a large package', t => {
  const {run, output, assets} = fixture(t);
  truncateSync(join(output, assets[0]), 256 * 1024 * 1024 + 1);
  run(['manifest', output], /exceeds 256 MiB/);
  assert(!existsSync(join(output, 'latest.json')));
});

const manual = {
  GITHUB_REPOSITORY: 'laynotes/KunTerminal', GITHUB_SHA: 'a'.repeat(40),
  GITHUB_EVENT_NAME: 'workflow_dispatch', GITHUB_REF: 'refs/heads/main', MODE: 'release', TAG: 'v1.2.3',
};
const tagPush = {...manual, GITHUB_EVENT_NAME: 'push', GITHUB_REF: 'refs/tags/v1.2.3', MODE: ''};

// In-memory GitHub API. Any unrecognized request fails the test. The signing
// fixtures use only the fresh throwaway keys created above.
function github() {
  const state = {
    head: manual.GITHUB_SHA, existing: [], tags: [], calls: [],
    draft: null, publication: null, corrupt: false, missing: false,
  };
  function run(args, input) {
    state.calls.push(args);
    if (args[0] === 'release') {
      assert.deepEqual(args.slice(0, 5), ['release', 'upload', manual.TAG, '--repo', manual.GITHUB_REPOSITORY]);
      state.draft.assets = args.slice(5).map(path => ({
        name: path.split('/').pop(), state: 'uploaded',
        digest: 'sha256:' + createHash('sha256').update(readFileSync(path)).digest('hex'),
      }));
      if (state.corrupt) state.draft.assets[0].digest = 'sha256:bad';
      if (state.missing) state.draft.assets.pop();
      return '';
    }
    assert.equal(args[0], 'api');
    const method = args[1] === '--method' ? args[2] : 'GET';
    const url = args[method === 'GET' ? 1 : 3].replace('repos/laynotes/KunTerminal/', '');
    if (method === 'POST' && url === 'releases') {
      assert(!state.draft);
      state.draft = {id: 42, ...JSON.parse(input), html_url: 'https://example.invalid/draft'};
      return JSON.stringify(state.draft);
    }
    if (method === 'PATCH' && url === 'releases/42') {
      state.publication = JSON.parse(input);
      return JSON.stringify({...state.draft, ...state.publication, html_url: 'https://example.invalid/published'});
    }
    assert.equal(method, 'GET');
    switch (url) {
      case 'branches/main': return JSON.stringify({commit: {sha: state.head}});
      case 'commits/refs%2Ftags%2Fv1.2.3': return JSON.stringify({sha: state.head});
      case 'git/matching-refs/tags/v1.2.3': return JSON.stringify(state.tags);
      case 'releases?per_page=100':
        return state.existing.concat(state.draft || []).map(item => JSON.stringify(item)).join('\n');
      case 'releases/42': return JSON.stringify(state.draft);
      default: assert.fail('Unexpected API request ' + url);
    }
  }
  return {run, state};
}

test('only a manual release from main or a matching pushed version tag can go live', () => {
  assert.equal(releaseTarget(manual).mode, 'release');
  assert.equal(releaseTarget(tagPush).mode, 'tag');
  for (const change of [
    {MODE:'check'}, {MODE:'other'}, {GITHUB_REF:'refs/heads/feature'}, {GITHUB_REF:'refs/tags/main'},
    {GITHUB_REPOSITORY:'fork/KunTerminal'}, {GITHUB_EVENT_NAME:'pull_request'},
    {...tagPush, GITHUB_REF:'refs/tags/v1.2.30'}, {TAG:'v1.2.3-rc.1'},
  ]) assert.throws(() => releaseTarget({...manual, ...change}));
});

test('preflight rejects duplicate drafts, exact tags, downgrades and stale commits before signing', () => {
  const {run, state} = github();
  const target = releaseTarget(manual);
  state.tags = [{ref:'refs/tags/v1.2.30'}];
  state.existing = [{id:1, tag_name:'v1.1.10', draft:false}];
  preflight(target, run);
  state.tags.push({ref:'refs/tags/v1.2.3'});
  assert.throws(() => preflight(target,run), /already exists/);
  state.tags = [];
  state.existing = [{id:2, tag_name:target.tag, draft:true}];
  assert.throws(() => preflight(target,run), /already exists/);
  state.existing = [{id:3, tag_name:'v1.2.10', draft:false}];
  assert.throws(() => preflight(target,run), /newer/);
  state.head = 'b'.repeat(40);
  assert.throws(() => preflight(target,run), /main changed/);
  assert.throws(() => preflight(releaseTarget(tagPush),run), /pushed tag/);
  assert(!state.draft);
});

test('manual release pins the SHA, discloses ad hoc signing, verifies 20 assets and becomes Latest', t => {
  const files = fixture(t);
  files.env.KUN_ADHOC_RELEASE = 'true';
  files.run(['manifest', files.output]);
  const feed = JSON.parse(readFileSync(join(files.output, 'latest.json')));
  assert.match(feed.notes, /^中文更新说明/);
  assert.match(feed.notes_en, /^English release notes/);
  assert.match(feed.notes_en, /not notarized by Apple Developer ID/);
  const {run, state} = github();
  const url = publish(releaseTarget(manual), files.output, run);
  assert.match(url, /published$/);
  assert.equal(state.draft.target_commitish, manual.GITHUB_SHA);
  assert.equal(state.draft.tag_name, manual.TAG);
  assert.equal(state.draft.assets.length,20);
  assert.equal(state.draft.draft, true);
  assert.match(state.draft.body,/未经 Apple Developer ID 签名和公证/);
  assert.deepEqual(state.publication,{draft:false, prerelease:false, make_latest:'true'});
});

test('missing or corrupted upload, or a changed main while uploading, leaves a private draft', t => {
  const files=fixture(t);
  files.env.KUN_ADHOC_RELEASE='true';
  files.run(['manifest',files.output]);
  for (const failure of ['corrupt', 'missing', 'moved']) {
    const {run,state}=github();
    state[failure]=true;
    assert.throws(() => publish(releaseTarget(manual),files.output,(args,input)=>{
      const result=run(args,input);
      if (state.moved && args[0]==='release') state.head='b'.repeat(40);
      return result;
    }),/draft unpublished|main changed/);
    assert(state.draft.draft);
    assert.equal(state.publication,null);
  }
});

test('a new tag updates only workspace versions and publishes the matching ad hoc release', t => {
  const files = fixture(t);
  const {workspace, env, output} = files;
  const manifest = join(workspace, 'Cargo.toml');
  const lock = join(workspace, 'Cargo.lock');
  const original = `[workspace]
members = ["crates/kun-core"]
[workspace.package]
edition = "2024"
version = "1.2.2"
[package]
name = "kun-gpui"
version.workspace = true
edition.workspace = true
`;
  writeFileSync(manifest, original);
  writeFileSync(join(workspace, 'crates/kun-core/Cargo.toml'),
    '[package]\nname="kun-core"\nversion.workspace=true\nedition.workspace=true\n');
  writeFileSync(join(workspace, 'crates/kun-core/src/lib.rs'), '');
  const registry = '[[package]]\nname = "other"\nversion = "1.2.2"\nsource = "registry+https://example.invalid/index"\n';
  const locked = version => 'version = 4\n' + registry + ['kun-core', 'kun-gpui'].map(name =>
    `[[package]]\nname = "${name}"\nversion = "${version}"\n`).join('');
  writeFileSync(lock, locked('1.2.2'));
  Object.assign(env, tagPush, {GITHUB_ACTIONS:'true', KUN_ADHOC_RELEASE:'true'});
  for (const tag of ['v01.2.3', 'v1.2.3-beta', 'v1.2', 'v1.2.3+build']) {
    env.GITHUB_REF_NAME = tag;
    env.GITHUB_REF = 'refs/tags/' + tag;
    files.run(['prepare-tag'], /stable tag/);
  }
  env.GITHUB_REF_NAME = tagPush.TAG;
  files.run(['prepare-tag'], /stable tag/);
  assert.equal(readFileSync(manifest, 'utf8'), original);
  assert.equal(readFileSync(lock, 'utf8'), locked('1.2.2'));
  env.GITHUB_REF = tagPush.GITHUB_REF;
  assert.equal(files.run(['prepare-tag']).trim(), '1.2.3');
  assert.equal(readFileSync(manifest, 'utf8'), original.replace('1.2.2', '1.2.3'));
  assert.equal(readFileSync(lock, 'utf8'), locked('1.2.3'));
  files.run(['manifest', output]);
  const feed = JSON.parse(readFileSync(join(output, 'latest.json')));
  assert.equal(feed.version, '1.2.3');
  for (const item of Object.values(feed.platforms)) assert(item.url.includes('/download/v1.2.3/'));
  const {run, state} = github();
  publish(releaseTarget(env), output, run);
  assert.match(state.draft.body, /未经 Apple Developer ID 签名和公证/);
  assert.equal(state.publication.make_latest, 'true');
});

test('draft stays unpublished and only notarized tags can omit the ad hoc notice', t => {
  const files = fixture(t);
  files.run(['manifest', files.output]);
  const draft = github();
  publish(releaseTarget({...manual, MODE:'draft'}), files.output, draft.run);
  assert(draft.state.draft.draft);
  assert.equal(draft.state.publication,null);
  const tag = github();
  assert.throws(() => publish(releaseTarget(tagPush), files.output, tag.run), /notice/);
  publish(releaseTarget({...tagPush, KUN_ADHOC_RELEASE:'false'}), files.output, tag.run);
  assert.equal(tag.state.publication.make_latest, 'true');
  const prod = github();
  assert.throws(() => publish(releaseTarget(manual), files.output, prod.run), /notice/);
  assert.equal(prod.state.draft,null);
});
