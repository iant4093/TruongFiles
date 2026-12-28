// @vitest-environment node
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname, resolve } from 'node:path';
import { beforeEach, afterEach, expect, it, vi } from 'vitest';
import { checkToolFolder } from '../scripts/verify-bundle.mjs';
import { stageTool } from '../scripts/tool-stage.mjs';

const base = resolve(tmpdir());
let root;
let config;
let prepare;
let tool, manifest;
beforeEach(() => {
  root = mkdtempSync(join(base, 'truongfiles-stage-'));
  config = {
    bin: join(root, 'bin'),
    target: join(root, 'cache'),
    platform: 'test',
    name: 'abc',
    version: '1',
    expected: ['abc', 'License.txt'],
    executables: ['abc'],
  };
  mkdirSync(config.bin);
  mkdirSync(config.target);
  tool = join(config.bin, 'abc', 'abc');
  manifest = join(config.bin, 'abc', 'manifest.json');
  prepare = vi.fn((dir) => {
    const path = join(dir, 'tool');
    writeFileSync(path, 'contents');
    return { abc: path, 'License.txt': path };
  });
});
afterEach(() => {
  if (root && dirname(root) === base) rmSync(root, { recursive: true, force: true, maxRetries: 3 });
});

it('reuses complete tool sets and repairs truncated manifests or altered files', () => {
  expect(stageTool(config, prepare)).toBe(true);
  expect(stageTool(config, prepare)).toBe(false);
  expect(prepare).toHaveBeenCalledTimes(1);
  for (const data of ['{', 'null', '{"version":"1","platform":"test","files":{}}']) {
    writeFileSync(manifest, data);
    expect(stageTool(config, prepare)).toBe(true);
  }
  writeFileSync(tool, 'incomplete');
  expect(stageTool(config, prepare)).toBe(true);
  expect(readFileSync(tool, 'utf8')).toBe('contents');
  const data = JSON.parse(readFileSync(manifest, 'utf8'));
  data.files = data.files.slice(0, 1);
  writeFileSync(manifest, JSON.stringify(data));
  expect(stageTool(config, prepare)).toBe(true);
  expect(stageTool(config, prepare)).toBe(false);
  expect(readdirSync(config.target)).toEqual([]);
});

it('keeps a previous tool available after a failed upgrade and replaces it on success', () => {
  stageTool(config, prepare);
  const next = { ...config, version: '2' };
  expect(() => stageTool(next, () => ({}))).toThrow('Incomplete');
  expect(() =>
    stageTool(next, () => ({ abc: tool, 'License.txt': join(root, 'missing') })),
  ).toThrow();
  expect(readFileSync(tool, 'utf8')).toBe('contents');
  expect(stageTool(config, prepare)).toBe(false);
  expect(stageTool(next, prepare)).toBe(true);
  expect(JSON.parse(readFileSync(manifest, 'utf8')).version).toBe('2');
  expect(readdirSync(config.target)).toEqual([]);
});

it('rejects output paths outside the target tool folder', () => {
  expect(() => stageTool({ ...config, name: '../tool' }, prepare)).toThrow('Invalid');
  expect(() => stageTool({ ...config, expected: ['../file'] }, prepare)).toThrow('Invalid');
  expect(prepare).not.toHaveBeenCalled();
});

it('checks installed tools, notices missing files and compares their content with the build', () => {
  stageTool(config, prepare);
  const folder = join(config.bin, config.name);
  const installed = join(root, 'installed');
  mkdirSync(installed);
  for (const file of readdirSync(folder))
    writeFileSync(join(installed, file), readFileSync(join(folder, file)));
  expect(checkToolFolder(folder, installed)).toBe(3);
  writeFileSync(join(installed, 'License.txt'), 'modified');
  expect(() => checkToolFolder(folder, installed)).toThrow(/differs/);
  rmSync(join(installed, 'License.txt'));
  expect(() => checkToolFolder(folder, installed)).toThrow(/ENOENT/);
});
