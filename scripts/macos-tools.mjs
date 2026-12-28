// Validate the executable itself. An SDK can be newer than the deployment
// target, and an otherwise correct archive can require a newer Mac.
import { closeSync, openSync, readSync } from 'node:fs';

export const minimumMacOS = '13.0';
const cpu = { x64: 0x01000007, arm64: 0x0100000c };

export function inspectMacTool(data, arch) {
  if (data.length < 32 || data.readUInt32LE(0) !== 0xfeedfacf || data.readUInt32LE(12) !== 2) {
    throw new Error('Expected a 64-bit Mach-O executable.');
  }
  if (!Object.hasOwn(cpu, arch) || data.readUInt32LE(4) !== cpu[arch]) {
    throw new Error(`Expected a macOS ${arch} executable.`);
  }
  const commands = data.readUInt32LE(16);
  const end = 32 + data.readUInt32LE(20);
  let offset = 32;
  let version = 0;
  const invalid = () => new Error('Invalid Mach-O load commands.');
  if (end > data.length) throw invalid();
  for (let i = 0; i < commands; i++) {
    if (offset + 8 > end) throw invalid();
    const tag = data.readUInt32LE(offset);
    const length = data.readUInt32LE(offset + 4);
    if (length < 8 || offset + length > end) throw invalid();
    if (tag === 0x32) {
      // LC_BUILD_VERSION: platform, minos, sdk, ntools
      if (length < 24 || data.readUInt32LE(offset + 8) !== 1) throw invalid();
      version = data.readUInt32LE(offset + 12);
    } else if (tag === 0x24) {
      // LC_VERSION_MIN_MACOSX
      if (length < 16) throw invalid();
      version = data.readUInt32LE(offset + 8);
    }
    offset += length;
  }
  if (offset !== end || !version) throw invalid();
  const actual = [version >>> 16, (version >>> 8) & 255, version & 255].join('.');
  const [major, minor] = minimumMacOS.split('.').map(Number);
  if (version > major * 65536 + minor * 256) {
    throw new Error(`Requires macOS ${actual}. Expected support for ${minimumMacOS}.`);
  }
  return actual;
}

export function verifyMacTool(path, arch) {
  const file = openSync(path, 'r');
  try {
    const header = Buffer.alloc(1024 * 1024);
    const n = readSync(file, header, 0, header.length, 0);
    return inspectMacTool(header.subarray(0, n), arch);
  } catch (error) {
    throw new Error(`${path}: ${error.message}`, { cause: error });
  } finally {
    closeSync(file);
  }
}
