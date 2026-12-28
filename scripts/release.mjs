#!/usr/bin/env node
// Local signed packages use the same artifact names and public key as the
// shared workflow. This command never publishes a release.
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyArtifactSignature } from '../.github/scripts/verify-minisign.mjs';

const script = fileURLToPath(import.meta.url);
const root = resolve(dirname(script), '..');
const conf = JSON.parse(readFileSync(join(root, 'src-tauri/tauri.conf.json'), 'utf8'));

export function platformAssets(platform, arch, version) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error('Expected a three-part version.');
  const product = conf.productName;
  if (platform === 'win32' && arch === 'x64') {
    return {
      key: 'windows-x86_64',
      bundles: 'nsis',
      artifact: join('nsis', `${product}_${version}_x64-setup.exe`),
      name: `${product}-Windows-Setup.exe`,
    };
  }
  if (platform === 'darwin' && ['arm64', 'x64'].includes(arch)) {
    return {
      key: arch === 'arm64' ? 'darwin-aarch64' : 'darwin-x86_64',
      bundles: 'app,dmg',
      artifact: join('macos', `${product}.app.tar.gz`),
      name: `${product}-macOS.app.tar.gz`,
      diskImage: join('dmg', `${product}_${version}_${arch === 'arm64' ? 'aarch64' : 'x64'}.dmg`),
    };
  }
  throw new Error('Use a native Windows x64 or macOS build host.');
}

export function confirmVersion(comment, expected) {
  const versions = comment.split('\t').filter((part) => part.startsWith('version:'));
  if (versions.length !== 1 || versions[0] !== `version:${expected}`)
    throw new Error(`The signed update version must be ${expected}.`);
}

export async function verifyPackage(path, version, publicKey) {
  const signature = readFileSync(path + '.sig', 'utf8').trim();
  const comment = await verifyArtifactSignature(path, signature, publicKey);
  confirmVersion(comment, version);
  return signature;
}

export function manifest(asset, version, signature, notes, timestamp = new Date()) {
  const base = conf.plugins.updater.endpoints[0];
  if (!base.endsWith('/releases/latest/download/latest.json') || !base.startsWith('https://'))
    throw new Error('Expected a GitHub Releases updater endpoint.');
  const url = base.replace('/latest/download/latest.json', `/download/v${version}/${asset.name}`);
  return {
    version,
    notes,
    pub_date: timestamp.toISOString(),
    platforms: { [asset.key]: { url, signature } },
  };
}

function node(args, env) {
  const child = spawnSync(process.execPath, args, {
    cwd: root,
    env,
    windowsHide: true,
    stdio: 'inherit',
  });
  if (child.error) throw child.error;
  if (child.status !== 0) throw new Error('Packaging stopped after a failed build step.');
}

async function main(args) {
  const ci = args.length === 1 && args[0] === '--verify-build';
  if (!ci && args.length && !(args.length === 2 && args[0] === '--notes'))
    throw new Error('Usage: npm run app:release [-- --notes "What changed"]');
  const key = conf.plugins.updater.pubkey.trim();
  const version = ci ? process.env.APP_VERSION : conf.version;
  const info = platformAssets(process.platform, process.arch, version);
  if (ci) {
    const file = join(root, 'release-assets', info.name);
    if (process.env.GITHUB_EVENT_NAME === 'pull_request' && !existsSync(file + '.sig')) {
      console.log('Unsigned pull request build. The launch check still applies.');
      return;
    }
    await verifyPackage(file, version, key);
    console.log(`Verified ${info.name} for v${version}.`);
    return;
  }

  if (!key || !process.env.TAURI_SIGNING_PRIVATE_KEY)
    throw new Error(
      'Signed builds require the configured public key and TAURI_SIGNING_PRIVATE_KEY. For local use, run npm run app:build.',
    );
  const { TAURI_SIGNING_PRIVATE_KEY, TAURI_SIGNING_PRIVATE_KEY_PASSWORD, ...env } = process.env;
  delete env.TAURI_SIGNING_PRIVATE_KEY_PATH;
  const signing = {
    ...env,
    TAURI_SIGNING_PRIVATE_KEY,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: TAURI_SIGNING_PRIVATE_KEY_PASSWORD || '',
  };
  if (!env.npm_execpath) throw new Error('Run this command with npm run app:release.');
  node(['scripts/prepare-tools.mjs'], env);
  node([env.npm_execpath, 'run', 'build'], env);
  const tauri = join(root, 'node_modules/@tauri-apps/cli/tauri.js');
  const windows = process.platform === 'win32';
  const config = JSON.stringify({
    build: { beforeBuildCommand: '' },
    bundle: { createUpdaterArtifacts: !windows },
  });
  node(
    [tauri, 'build', '--ci', '--bundles', info.bundles, '--config', config, '--', '--locked'],
    windows ? env : signing,
  );
  const out = resolve(root, env.CARGO_TARGET_DIR || 'target', 'release/bundle');
  const file = join(out, info.artifact);
  // On Windows the installer is the updater artifact. Pass the signing
  // material to the dedicated signer only, after compilation and bundling.
  if (windows) node([tauri, 'signer', 'sign', '--app-version', version, file], signing);
  const signature = await verifyPackage(file, version, key);
  const assets = join(out, 'release-assets', info.key, version);
  mkdirSync(assets, { recursive: true });
  copyFileSync(file, join(assets, info.name));
  copyFileSync(file + '.sig', join(assets, info.name + '.sig'));
  if (info.diskImage)
    copyFileSync(join(out, info.diskImage), join(assets, conf.productName + '-macOS.dmg'));
  const metadata = manifest(info, version, signature, args[1] || '');
  writeFileSync(join(assets, 'latest.json'), JSON.stringify(metadata, null, 2) + '\n');
  console.log(`Verified ${info.name} for v${version}. Staged locally in ${assets}.`);
}

if (process.argv[1] === script) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
