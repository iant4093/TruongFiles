// Publish a complete, verified tool directory in one step. If a download or
// compiler fails, the last usable tool set remains available to dev builds.
import { createHash } from 'node:crypto';
import {
  chmodSync,
  closeSync,
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readdirSync,
  readSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';

export function hash(path) {
  const digest = createHash('sha256');
  const buffer = Buffer.allocUnsafe(1024 * 1024);
  const fd = openSync(path, 'r');
  try {
    let size;
    while ((size = readSync(fd, buffer, 0, buffer.length, null)) !== 0)
      digest.update(buffer.subarray(0, size));
    return digest.digest('hex');
  } finally {
    closeSync(fd);
  }
}

const exact = (files, expected) =>
  files.length === expected.length && expected.every((name) => files.includes(name));

function verified(folder, version, platform, expected, executables) {
  try {
    const manifest = join(folder, 'manifest.json');
    if (!existsSync(manifest) || !lstatSync(manifest).isFile()) return false;
    const data = JSON.parse(readFileSync(manifest, 'utf8'));
    if (data?.version !== version || data.platform !== platform || !Array.isArray(data.files))
      return false;
    if (
      !exact(readdirSync(folder), [...expected, 'manifest.json']) ||
      !exact(
        data.files.map((file) => file?.name),
        expected,
      )
    )
      return false;
    return data.files.every(({ name, sha256 }) => {
      const file = join(folder, name);
      const stats = lstatSync(file);
      return (
        stats.isFile() &&
        (!executables.includes(name) ||
          process.platform === 'win32' ||
          (stats.mode & 0o111) !== 0) &&
        hash(file) === sha256
      );
    });
  } catch (e) {
    if (e instanceof SyntaxError || e?.code === 'ENOENT') return false;
    throw e;
  }
}

export function stageTool(
  { bin, target, platform, name, version, expected, executables = [] },
  prepare,
) {
  const folder = resolve(bin, name);
  if (
    dirname(folder) !== resolve(bin) ||
    !/^[a-z0-9]+$/.test(name) ||
    expected.some((file) => !/^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/.test(file))
  )
    throw new Error('Invalid tool output path.');
  if (existsSync(folder) && !lstatSync(folder).isDirectory())
    throw new Error(`Expected a directory at ${folder}`);
  if (verified(folder, version, platform, expected, executables)) return false;
  const scratch = mkdtempSync(join(resolve(target), 'unpack-'));
  const output = join(scratch, 'output');
  const previous = join(scratch, 'previous');
  let keepBackup = false;
  try {
    const files = prepare(scratch);
    if (!exact(Object.keys(files), expected)) throw new Error(`Incomplete tool set for ${name}`);
    mkdirSync(output);
    const stamp = Object.entries(files).map(([dest, from]) => {
      const path = join(output, dest);
      copyFileSync(from, path);
      if (executables.includes(dest)) chmodSync(path, 0o755);
      return { name: dest, sha256: hash(path) };
    });
    writeFileSync(
      join(output, 'manifest.json'),
      JSON.stringify({ platform, version, files: stamp }, null, 2) + '\n',
    );
    if (existsSync(folder)) {
      renameSync(folder, previous);
      keepBackup = true;
    }
    try {
      renameSync(output, folder);
      keepBackup = false;
    } catch (error) {
      if (keepBackup) {
        try {
          renameSync(previous, folder);
          keepBackup = false;
        } catch {
          throw new Error(`Failed to restore ${name}. The previous tool is in ${previous}`, {
            cause: error,
          });
        }
      }
      throw error;
    }
    return true;
  } finally {
    if (!keepBackup && dirname(scratch) === resolve(target))
      rmSync(scratch, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
  }
}
