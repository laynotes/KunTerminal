// Release tools use Node's built-in Ed25519 support. Neither Cargo nor an
// external signing program needs access to the release private key.
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, randomUUID, sign, verify } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, unlinkSync, writeFileSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { prepareTagVersion, workspaceVersion } from './release-version.mjs';

const root = realpathSync(fileURLToPath(new URL('..', import.meta.url)));
const publicFile = join(root, 'packaging/update-public-key.txt');

function check(condition, message) {
  if (!condition) throw new Error(message);
}

function rawPublicKey(key) {
  return Buffer.from(key.export({format: 'jwk'}).x, 'base64url').toString('base64');
}

function generate(directory) {
  check(directory && isAbsolute(directory), 'Specify a new absolute key directory outside the repository');
  // Resolve parent symlinks before checking that this is outside the worktree.
  const dest = join(realpathSync(dirname(resolve(directory))), basename(resolve(directory)));
  const path = relative(root, dest);
  check(isAbsolute(path) || path.startsWith('..' + sep), 'Keep signing keys outside the repository');
  mkdirSync(dest, {mode: 0o700}); // Deliberately reject existing directories.
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  const pkcs8 = privateKey.export({format: 'der', type: 'pkcs8'}).toString('base64');
  writeFileSync(join(dest, 'private-key.txt'), pkcs8 + '\n', {flag: 'wx', mode: 0o600});
  writeFileSync(join(dest, 'public-key.txt'), rawPublicKey(publicKey) + '\n', {flag: 'wx', mode: 0o644});
  console.log('Created Ed25519 key pair in ' + dest);
}

function packageApp(formats, output) {
  check(['deb', 'appimage', 'deb,appimage', 'nsis'].includes(formats) && output, 'Expected formats and output directory');
  const version = workspaceVersion();
  const template = readFileSync(join(root, 'Packager.toml'), 'utf8');
  // cargo-packager resolves the command, binaries and icons relative to the config file.
  const config = join(root, '.packager-' + randomUUID() + '.toml');
  writeFileSync(config, 'version = "' + version + '"\n' + template, {flag: 'wx'});
  try {
    execFileSync('cargo', ['packager', '--release', '--config', config, '--formats', formats,
      '--out-dir', resolve(output)], {cwd: root, stdio: 'inherit'});
  } finally {
    unlinkSync(config);
  }
}

function signingKey() {
  const encoded = process.env.KUN_UPDATE_PRIVATE_KEY?.trim();
  check(encoded, 'Missing KUN_UPDATE_PRIVATE_KEY in the release environment');
  const bytes = Buffer.from(encoded, 'base64');
  check(bytes.toString('base64') === encoded, 'KUN_UPDATE_PRIVATE_KEY must be base64 PKCS8 DER');
  const key = createPrivateKey({key: bytes, format: 'der', type: 'pkcs8'});
  check(key.asymmetricKeyType === 'ed25519', 'An Ed25519 key is required');
  const pinned = existsSync(publicFile) && readFileSync(publicFile, 'utf8').trim();
  const env = process.env.KUN_UPDATE_PUBLIC_KEY?.trim();
  check(!process.env.GITHUB_ACTIONS || pinned, 'Commit packaging/update-public-key.txt before publishing');
  check(!pinned || !env || env === pinned, 'Public key differs from packaging/update-public-key.txt');
  check(rawPublicKey(createPublicKey(key)) === (pinned || env), 'Signing key does not match the client public key');
  return key;
}

function packages(version) {
  const prefix = 'KunTerminal-' + version;
  return {
    'macos-aarch64': ['app-zip', prefix + '-arm64.app.zip', prefix + '-arm64.dmg', prefix + '-arm64.pkg'],
    'macos-x86_64': ['app-zip', prefix + '-x86_64.app.zip', prefix + '-x86_64.dmg', prefix + '-x86_64.pkg'],
    'windows-x86_64': ['nsis', 'KunTerminal_' + version + '_x64-setup.exe', prefix + '-windows-x64.zip'],
    'linux-x86_64': ['appimage', 'KunTerminal_' + version + '_x86_64.AppImage', 'KunTerminal_' + version + '_amd64.deb'],
    'linux-aarch64': ['appimage', 'KunTerminal_' + version + '_aarch64.AppImage', 'KunTerminal_' + version + '_arm64.deb'],
  };
}

function activeTargets() {
  const targets = Object.keys(packages(workspaceVersion()));
  const configured = process.env.KUN_RELEASE_TARGETS?.trim();
  if (!configured) return targets;
  const selected = configured.split(',').map(name => name.trim()).filter(Boolean);
  check(selected.length, 'KUN_RELEASE_TARGETS is empty');
  for (const name of selected) check(targets.includes(name), 'Unknown release target: ' + name);
  check(new Set(selected).size === selected.length, 'Duplicate release target in KUN_RELEASE_TARGETS');
  return selected;
}

function checksum(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function releaseNotes(version, english = false) {
  const file = join(root, 'packaging', english ? 'release-notes.en.md' : 'release-notes.md');
  const override = english ? process.env.KUN_RELEASE_NOTES_EN : process.env.KUN_RELEASE_NOTES;
  const notes = override || (existsSync(file) && readFileSync(file, 'utf8'));
  const text = notes ? notes.trim() : 'KunTerminal ' + version;
  // Include the notice in both the signed update feed and the GitHub release.
  if (process.env.KUN_ADHOC_RELEASE === 'true') {
    if (english) {
      if (!text.includes('not notarized by Apple Developer ID')) {
        return text + '\n\n> The macOS build is ad-hoc signed and not notarized by Apple Developer ID. The system may block the first launch.';
      }
    } else if (!text.includes('未经 Apple Developer ID 签名和公证')) {
      return text + '\n\n> macOS 使用临时签名，未经 Apple Developer ID 签名和公证。首次打开时系统可能会拦截。';
    }
  }
  return text;
}

function manifest(directory, option, platform, dryRun = false) {
  check(directory && (!option || (option === '--platform' && platform)), 'Expected output directory and optional --platform target');
  const version = workspaceVersion();
  const bundles = packages(version);
  const targets = activeTargets();
  check(!platform || Object.hasOwn(bundles, platform), 'Unknown update target');
  if (!platform) {
    const allowed = targets.flatMap(target => bundles[target].slice(1));
    for (const name of readdirSync(directory)) {
      check(allowed.includes(name), 'Unexpected release file: ' + name);
    }
  }
  const daemon = readFileSync(join(root, 'crates/kun-core/src/daemon.rs'), 'utf8');
  const protocol = Number(daemon.match(/^(?:pub )?const PROTOCOL_VERSION:\s*u16\s*=\s*(\d+);/m)?.[1]);
  check(Number.isInteger(protocol) && protocol > 0, 'Cannot read daemon PROTOCOL_VERSION');
  const key = dryRun ? generateKeyPairSync('ed25519').privateKey : signingKey();
  const publicKey = createPublicKey(key);
  const signatures = new Map();
  const sums = new Map();
  const platforms = {};
  function signed(name, bytes) {
    const signature = sign(null, bytes, key);
    check(verify(null, bytes, publicKey, signature), 'Signing failed for ' + name);
    const value = signature.toString('base64');
    signatures.set(name + '.sig', value + '\n');
    return value;
  }
  for (const target of platform ? [platform] : targets) {
    const [format, update, ...manual] = bundles[target];
    for (const name of [update, ...manual]) {
      const path = join(directory, name);
      if (platform && name !== update && !existsSync(path)) continue;
      const file = lstatSync(path);
      check(file.isFile(), 'Expected a regular file: ' + name);
      check(name !== update || file.size <= 256 * 1024 * 1024, 'Update package exceeds 256 MiB: ' + name);
      const bytes = readFileSync(path);
      check(bytes.length, 'Empty asset: ' + name);
      const sha256 = checksum(bytes);
      sums.set(name, sha256);
      if (name === update) {
        platforms[target] = {
          url: 'https://github.com/laynotes/KunTerminal/releases/download/v' + version + '/' + name,
          signature: signed(name, bytes), sha256, size: bytes.length, format,
        };
      }
    }
  }
  const metadata = {
    version, notes: releaseNotes(version), notes_en: releaseNotes(version, true),
    pub_date: new Date().toISOString(), daemon_protocol: protocol, platforms,
  };
  const bytes = Buffer.from(JSON.stringify(metadata, null, 2) + '\n');
  check(bytes.length <= 128 * 1024, 'Update manifest exceeds 128 KiB');
  signed('latest.json', bytes);
  // Validate the complete matrix with an ephemeral key without leaving
  // a publishable-looking manifest signed with a throwaway key.
  if (dryRun) return console.log('Verified all release assets and signing logic (dry run)');
  const write = (name, content) => {
    writeFileSync(join(directory, name), content, {flag: 'wx'});
    sums.set(name, checksum(content));
  };
  for (const [name, signature] of signatures) write(name, signature);
  write('latest.json', bytes);
  write('SHA256SUMS', [...sums].map(([name, hash]) => hash + '  ' + name + '\n').join(''));
  console.log('Signed v' + version + ' for ' + Object.keys(platforms).join(', '));
}

function main([command, ...args]) {
  switch (command) {
    case 'keygen': return generate(args[0]);
    case 'prepare-tag': return console.log(prepareTagVersion());
    case 'version': {
      const version = workspaceVersion();
      if (args.length) check(args[0] === 'v' + version, 'Release tag must be v' + version);
      return console.log(version);
    }
    case 'package': return packageApp(...args);
    case 'check-assets': return manifest(args[0], undefined, undefined, true);
    case 'check-key': signingKey(); return;
    case 'manifest': return manifest(args[0], args[1], args[2]);
    default: throw new Error('Expected keygen, version, prepare-tag, package, check-key, check-assets, or manifest');
  }
}

try {
  main(process.argv.slice(2));
} catch (error) {
  console.error('Release failed: ' + error.message);
  process.exitCode = 1;
}
