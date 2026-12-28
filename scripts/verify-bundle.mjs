// Run after the template's launch check on a clean build runner. Verify the
// installed resources, including files the app only touches on first use.
import { spawnSync } from 'node:child_process';
import { lstatSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyMacTool } from './macos-tools.mjs';
import { hash } from './tool-stage.mjs';

const script = fileURLToPath(import.meta.url);
const root = resolve(dirname(script), '..');
const staged = join(root, 'src-tauri', 'binaries');
const product = JSON.parse(
  readFileSync(join(root, 'src-tauri/tauri.conf.json'), 'utf8'),
).productName;

export function checkToolFolder(source, installed) {
  if (!lstatSync(installed).isDirectory()) throw new Error(`Missing tool directory ${installed}`);
  // Compare with the staging tree, not a manifest read from the installation.
  const files = readdirSync(source);
  for (const name of files) {
    const file = join(installed, name);
    const info = lstatSync(file);
    if (!info.isFile() || !info.size) throw new Error(`Missing or empty resource ${file}`);
    if (process.platform === 'darwin' && ['ffmpeg', 'ffprobe', '7zz', 'rclone'].includes(name)) {
      // The app signing pass can change Mach-O headers and embedded signatures.
      verifyMacTool(file, process.arch);
    } else if (hash(file) !== hash(join(source, name))) {
      throw new Error(`Bundled resource differs from the staged file: ${name}`);
    }
  }
  return files.length;
}

function installedTools() {
  if (process.env.GITHUB_ACTIONS !== 'true' || !process.env.BUNDLE_DIR)
    throw new Error('The installation check needs the CI launch step.');
  if (process.platform === 'win32') return join(process.env.LOCALAPPDATA, product, 'tools');
  if (process.platform === 'darwin')
    return resolve(
      process.env.BUNDLE_DIR,
      'macos',
      product + '.app',
      'Contents',
      'Resources',
      'tools',
    );
  throw new Error('A Windows or macOS runner is required.');
}

function verifyTools(folder) {
  let files = 0;
  for (const name of ['7zz', 'fonts', 'ffmpeg', 'rclone'])
    files += checkToolFolder(join(staged, name), join(folder, name));

  for (const [name, args, check] of [
    ['7zz', ['i'], /7-Zip/],
    ['rclone', ['version'], /rclone v\d/],
    ['ffprobe', ['-version'], /ffprobe version/],
    ['ffmpeg', ['-hide_banner', '-encoders'], /libmp3lame/],
  ]) {
    const cwd = join(folder, name === 'ffprobe' ? 'ffmpeg' : name);
    const exe = join(cwd, name + (process.platform === 'win32' ? '.exe' : ''));
    const result = spawnSync(exe, args, {
      cwd,
      windowsHide: true,
      encoding: 'utf8',
      timeout: 15000,
    });
    if (result.status !== 0 || !check.test(result.stdout))
      throw new Error(`The bundled ${name} could not run or lacks a required feature.`);
    if (
      name === 'ffmpeg' &&
      !result.stdout.includes(process.platform === 'win32' ? 'libx264' : 'h264_videotoolbox')
    )
      throw new Error('Missing H.264 encoder.');
  }
  console.log(`Verified ${files} resources and launched 7-Zip, rclone, FFprobe and FFmpeg.`);
}

if (process.argv[1] === script)
  verifyTools(process.argv[2] === '--staged' ? staged : installedTools());
