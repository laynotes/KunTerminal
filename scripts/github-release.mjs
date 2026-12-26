// Runs in the metadata and publication steps, never in the step holding the private key.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { stableTag } from './release-version.mjs';

const repo = 'laynotes/KunTerminal';
const api = 'repos/' + repo;
const fail = message => { throw new Error(message); };

function gh(args, input) {
  return execFileSync('gh', args, {encoding: 'utf8', input, stdio: ['pipe', 'pipe', 'inherit']}).trim();
}

function newerThan(a, b) {
  const previous = stableTag.exec(b);
  if (!previous) return true; // Only compare stable KunTerminal version tags.
  const next = stableTag.exec(a);
  for (let i = 1; i <= 3; i++) {
    if (next[i] !== previous[i]) return BigInt(next[i]) > BigInt(previous[i]);
  }
  return false;
}

export function releaseTarget(env) {
  const { GITHUB_REPOSITORY, GITHUB_REF: ref, GITHUB_SHA: sha, GITHUB_EVENT_NAME: event, TAG: tag, MODE } = env;
  if (GITHUB_REPOSITORY !== repo || !stableTag.test(tag) || !/^[0-9a-f]{40}$/.test(sha)) {
    fail('Invalid repository, release version or commit');
  }
  if (event === 'push' && ref === 'refs/tags/' + tag) {
    return {tag, sha, mode: 'tag', adhoc: env.KUN_ADHOC_RELEASE !== 'false'};
  }
  if (event === 'workflow_dispatch') {
    if (MODE === 'release' && ref === 'refs/heads/main') return {tag, sha, mode: MODE};
    if (MODE === 'draft' && ref.startsWith('refs/heads/')) return {tag, sha, mode: MODE};
  }
  fail('Only main can publish a manual release. Check mode cannot publish.');
}

// Both the branch and tag may change during a multi-platform build. Never
// resolve a branch name as the target of a release or overwrite a prior build.
export function preflight(target, run = gh, ownDraftId = null) {
  const {tag, sha, mode} = target;
  const get = path => JSON.parse(run(['api', api + '/' + path]));
  if (mode === 'release' && get('branches/main').commit.sha !== sha) {
    fail('main changed during this run. Start a new release from the latest commit.');
  }
  if (mode === 'tag') {
    if (get('commits/' + encodeURIComponent('refs/tags/' + tag)).sha !== sha) {
      fail('The pushed tag no longer points to the checked-out commit.');
    }
  } else {
    const refs = get('git/matching-refs/tags/' + tag);
    if (refs.some(item => item.ref === 'refs/tags/' + tag)) {
      fail(tag + ' already exists. Bump the workspace version and update Cargo.lock first.');
    }
  }
  const lines = run(['api', api + '/releases?per_page=100', '--paginate', '--jq',
    '.[] | {id, tag_name, draft, prerelease} | @json']);
  for (const line of lines.split('\n').filter(Boolean)) {
    const release = JSON.parse(line);
    if (release.draft && release.id === ownDraftId) continue;
    if (release.tag_name === tag) fail('A release or draft already exists for ' + tag);
    if (mode !== 'draft' && !release.draft && !release.prerelease && !newerThan(tag, release.tag_name)) {
      fail(tag + ' must be newer than ' + release.tag_name);
    }
  }
}

export function publish(target, directory, run = gh) {
  const {tag, sha, mode} = target;
  const manifest = JSON.parse(readFileSync(resolve(directory, 'latest.json'), 'utf8'));
  if ('v' + manifest.version !== tag) fail('The manifest version differs from the release tag.');
  if ((mode === 'release' || target.adhoc) && !manifest.notes.includes('未经 Apple Developer ID 签名和公证')) {
    fail('Missing ad hoc macOS signing notice in the signed manifest.');
  }
  const files = readdirSync(directory).sort();
  // macOS targets ship three packages; the others ship two. Each platform gets
  // one detached update signature, plus latest.json, its signature and SHA256SUMS.
  const entries = Object.values(manifest.platforms);
  const packageCount = entries.reduce((total, item) => total + (item.format === 'app-zip' ? 3 : 2), 0);
  const expected = packageCount + entries.length + 3;
  if (files.length !== expected) fail('Incomplete release asset set.');
  const hashes = new Map(files.map(name => [name, 'sha256:' + createHash('sha256')
    .update(readFileSync(resolve(directory, name))).digest('hex')]));
  preflight(target, run);
  const draftOnly = mode === 'draft';
  const title = (draftOnly ? '[TEST] ' : '') + 'KunTerminal ' + tag;
  const notes = draftOnly ? 'Internal test only. Do not publish this draft.\n\n' + manifest.notes : manifest.notes;
  const releases = api + '/releases';
  const write = (method, url, data) => JSON.parse(run(
    ['api', '--method', method, url, '--input', '-'], JSON.stringify(data)));
  const draft = write('POST', releases, {
    tag_name: tag, target_commitish: sha, name: title, body: notes, draft: true, prerelease: false,
  });
  if (!draft.draft || draft.tag_name !== tag || !Number.isSafeInteger(draft.id)) fail('Unexpected draft.');
  run(['release', 'upload', tag, '--repo', repo, ...files.map(name => resolve(directory, name))]);
  const url = releases + '/' + draft.id;
  const uploaded = JSON.parse(run(['api', url]));
  if (!uploaded.draft || uploaded.prerelease || uploaded.tag_name !== tag ||
      (mode !== 'tag' && uploaded.target_commitish !== sha)) fail('Draft target changed.');
  for (const asset of uploaded.assets) {
    if (asset.state !== 'uploaded' || asset.digest !== hashes.get(asset.name) || !hashes.delete(asset.name)) {
      fail('Uploaded release asset failed verification. Leaving the draft unpublished.');
    }
  }
  if (hashes.size) fail('Missing release assets. Leaving the draft unpublished.');
  if (draftOnly) return uploaded.html_url;

  preflight(target, run, draft.id);
  const published = write('PATCH', url, {draft: false, prerelease: false, make_latest: 'true'});
  if (published.draft || published.prerelease || published.tag_name !== tag) fail('Unexpected publication result.');
  return published.html_url;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const target = releaseTarget(process.env);
    const head = execFileSync('git', ['rev-parse', 'HEAD'], {encoding: 'utf8'}).trim();
    if (head !== target.sha) fail('Checked-out commit differs from GITHUB_SHA.');
    if (process.argv[2] === 'preflight') preflight(target);
    else if (process.argv[2] === 'publish') console.log(publish(target, 'assets'));
    else fail('Expected preflight or publish.');
  } catch (error) {
    console.error('Release failed: ' + error.message);
    process.exitCode = 1;
  }
}
