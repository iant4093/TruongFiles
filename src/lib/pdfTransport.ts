import { invoke } from '@tauri-apps/api/core';
import { PDFDataRangeTransport, getDocument } from 'pdfjs-dist/legacy/build/pdf.mjs';
import { describeError } from './ipc';

const block = 2 * 1024 * 1024;
const chunk = 256 * 1024;
export class PdfRanges extends PDFDataRangeTransport {
  stopped = false;
  constructor(
    private token: string,
    length: number,
    private fail: (message: string) => void,
  ) {
    super(length, null, true);
  }
  override requestDataRange(begin: number, end: number) {
    void this.read(begin, end).catch((err) => {
      if (!this.stopped) {
        this.abort();
        this.fail(describeError(err));
      }
    });
  }
  private async read(begin: number, end: number) {
    if (
      !Number.isSafeInteger(begin) ||
      !Number.isSafeInteger(end) ||
      begin < 0 ||
      end <= begin ||
      end > this.length ||
      end - begin > 128 * 1024 * 1024
    )
      throw new Error('Invalid or oversized PDF range.');
    const bytes = new Uint8Array(end - begin);
    for (let offset = begin; offset < end; offset += block) {
      if (this.stopped) return;
      const count = Math.min(end - offset, block);
      const part = await invoke<ArrayBuffer>('preview_chunk', { token: this.token, offset, count });
      if (this.stopped) return;
      if (part.byteLength !== count) throw new Error('PDF changed during preview.');
      bytes.set(new Uint8Array(part), offset - begin);
    }
    this.onDataRange(begin, bytes);
  }
  override abort() {
    this.stopped = true;
  }
}

// Request only the portions PDF.js needs for the current page. No whole-file
// copies are needed for cloud documents, including on repeated page turns.
export function openPdf(
  token: string,
  length: number,
  assets: string,
  onError: (message: string) => void,
) {
  const range = new PdfRanges(token, length, (message) => {
    onError(message);
    stop();
  });
  const task = getDocument({
    range,
    rangeChunkSize: chunk,
    disableAutoFetch: true,
    disableStream: true,
    useWasm: false,
    enableXfa: false,
    maxImageSize: 64 * 1024 * 1024,
    cMapUrl: assets + 'cmaps/',
    cMapPacked: true,
    standardFontDataUrl: assets + 'standard_fonts/',
    wasmUrl: assets + 'wasm/',
    iccUrl: assets + 'iccs/',
  });
  let closed = false;
  function stop() {
    if (closed) return;
    closed = true;
    range.abort();
    void task.destroy().catch(() => {});
  }
  return { task, stop };
}
