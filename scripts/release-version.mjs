import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
export const stableTag = /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

function workspace() {
  // Do not pass signing credentials through to Cargo or any build script.
  const { KUN_UPDATE_PRIVATE_KEY, ...env } = process.env;
  const {packages} = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--offline', '--no-deps', '--format-version', '1'],
    {cwd: root, encoding: 'utf8', env}));
  const version = packages.find(pkg => pkg.name === 'kun-gpui')?.version;
  if (!version || !packages.every(pkg => pkg.version === version)) throw new Error('Workspace package versions do not agree');
  if (!stableTag.test('v' + version)) throw new Error('Invalid release version in Cargo.toml');
  return {version, packages};
}

export function workspaceVersion() {
  return workspace().version;
}

// Each Actions job starts from the original commit. Change only its disposable
// checkout, keeping Cargo's locked dependency graph and all registry versions.
export function prepareTagVersion() {
  const {GITHUB_ACTIONS, GITHUB_EVENT_NAME, GITHUB_REF, GITHUB_REF_NAME: tag} = process.env;
  if (GITHUB_ACTIONS !== 'true' || GITHUB_EVENT_NAME !== 'push' ||
      GITHUB_REF !== 'refs/tags/' + tag || !stableTag.test(tag)) {
    throw new Error('Expected a pushed stable tag vMAJOR.MINOR.PATCH');
  }
  const next = tag.slice(1);
  const {version, packages} = workspace();
  const manifest = join(root, 'Cargo.toml');
  const lock = join(root, 'Cargo.lock');
  const sections = readFileSync(manifest, 'utf8').split(/(?=^\[)/m);
  const index = sections.findIndex(section => /^\[workspace\.package\]\s*$/m.test(section));
  const versionLine = /^(version\s*=\s*")([^"]+)"/m;
  if (sections[index]?.match(versionLine)?.[2] !== version) {
    throw new Error('Expected the shared [workspace.package] version in Cargo.toml');
  }
  const replaceVersion = entry => entry.replace(versionLine, (_, prefix) => prefix + next + '"');
  sections[index] = replaceVersion(sections[index]);

  const pending = new Set(packages.map(pkg => pkg.name));
  const updatedLock = readFileSync(lock, 'utf8').split(/(?=^\[\[package\]\])/m).map(entry => {
    const name = entry.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
    if (!pending.has(name) || /^source\s*=/m.test(entry)) return entry;
    if (entry.match(versionLine)?.[2] !== version) throw new Error('Stale Cargo.lock entry for ' + name);
    pending.delete(name);
    return replaceVersion(entry);
  }).join('');
  if (pending.size) throw new Error('Missing workspace packages in Cargo.lock: ' + [...pending].join(', '));

  writeFileSync(manifest, sections.join(''));
  writeFileSync(lock, updatedLock);
  if (workspaceVersion() !== next) throw new Error('Workspace version differs from the pushed tag');
  return next;
}
