// @vitest-environment node
import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';
import { inspectMacTool, minimumMacOS } from '../scripts/macos-tools.mjs';

function machO(cpu, required, modern = true) {
  const length = modern ? 24 : 16;
  const bytes = Buffer.alloc(32 + length);
  bytes.writeUInt32LE(0xfeedfacf);
  bytes.writeUInt32LE(cpu, 4);
  bytes.writeUInt32LE(2, 12);
  bytes.writeUInt32LE(1, 16);
  bytes.writeUInt32LE(length, 20);
  bytes.writeUInt32LE(modern ? 0x32 : 0x24, 32);
  bytes.writeUInt32LE(length, 36);
  if (modern) bytes.writeUInt32LE(1, 40);
  bytes.writeUInt32LE(required, modern ? 44 : 40);
  bytes.writeUInt32LE(0x1a0500, modern ? 48 : 44);
  return bytes;
}

it('matches the package deployment target and accepts a newer build SDK', () => {
  const config = JSON.parse(
    readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'),
  );
  expect(config.bundle.macOS.minimumSystemVersion).toBe(minimumMacOS);
  expect(inspectMacTool(machO(0x100000c, 0x0d0000), 'arm64')).toBe('13.0.0');
  expect(inspectMacTool(machO(0x1000007, 0x0a0f00, false), 'x64')).toBe('10.15.0');
});
it('refuses helpers for another processor, a newer OS, or a truncated executable', () => {
  const data = machO(0x100000c, 0x1a0000);
  expect(() => inspectMacTool(data, 'arm64')).toThrow(/macOS 26/);
  expect(() => inspectMacTool(data, 'x64')).toThrow(/x64/);
  expect(() => inspectMacTool(data.subarray(0, 45), 'arm64')).toThrow(/load commands/);
  expect(() => inspectMacTool(Buffer.alloc(8), 'arm64')).toThrow(/Mach-O/);
  data.writeUInt32LE(0, 36);
  expect(() => inspectMacTool(data, 'arm64')).toThrow(/load commands/);
});
