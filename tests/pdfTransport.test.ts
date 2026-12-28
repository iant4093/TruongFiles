// @vitest-environment node

import { afterEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { openPdf, PdfRanges } from '../src/lib/pdfTransport';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
afterEach(() => vi.resetAllMocks());

// A complete PDF with one painted page, a distant xref, and an unneeded
// interior stream. The test exercises the real PDF.js worker in Node.
function documentBytes() {
  const stream = '0.2 0.4 0.6 rg 0 0 80 90 re f\n';
  const gap = 2 * 1024 * 1024;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 80 90] /Resources << >> /Contents 4 0 R >>',
    `<< /Length ${stream.length} >>\nstream\n${stream}endstream`,
    `<< /Length ${gap} >>\nstream\n${'x'.repeat(gap)}\nendstream`,
  ];
  let data = '%PDF-1.7\n';
  let xref = `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  objects.forEach((object, i) => {
    xref += `${String(data.length).padStart(10, '0')} 00000 n \n`;
    data += `${i + 1} 0 obj\n${object}\nendobj\n`;
  });
  data += `${xref}trailer\n<< /Root 1 0 R /Size ${objects.length + 1} >>\nstartxref\n${data.length}\n%%EOF\n`;
  return new TextEncoder().encode(data);
}

it('opens a valid PDF with real PDF.js and fetches only the needed remote regions', async () => {
  const bytes = documentBytes();
  let total = 0;
  const requests: number[] = [];
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    const { offset, count, token } = args as { offset: number; count: number; token: string };
    expect(cmd).toBe('preview_chunk');
    expect(token).toBe('fixture');
    total += count;
    requests.push(offset);
    return bytes.slice(offset, offset + count).buffer;
  });
  const fail = vi.fn();
  const { task, stop } = openPdf('fixture', bytes.length, '/pdf-assets/', fail);
  try {
    const pdf = await task.promise;
    expect(pdf.numPages).toBe(1);
    const page = await pdf.getPage(1);
    expect(page.getViewport({ scale: 1 })).toMatchObject({ width: 80, height: 90 });
    expect((await page.getOperatorList()).fnArray.length).toBeGreaterThan(0);
    expect(requests).toContain(0);
    expect(requests.some((offset) => offset > bytes.length / 2)).toBe(true);
    expect(total).toBeLessThan(bytes.length / 2);
    expect(fail).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});

it('splits large requests into bounded IPC reads and assembles the requested region', async () => {
  const cap = 2 * 1024 * 1024;
  const range = new PdfRanges('pages', cap + 200, vi.fn());
  vi.mocked(invoke).mockImplementation(async (_cmd, args) => {
    const { count, offset } = args as { count: number; offset: number };
    return new Uint8Array(count).fill(offset === 10 ? 7 : 42).buffer;
  });
  const receive = vi.fn();
  range.transportReady(receive);
  range.requestDataRange(10, cap + 37);
  await vi.waitFor(() => expect(receive).toHaveBeenCalledTimes(1));
  const { begin: offset, chunk: bytes } = receive.mock.calls[0][0] as {
    begin: number;
    chunk: Uint8Array;
  };
  expect(offset).toBe(10);
  expect(bytes).toHaveLength(cap + 27);
  expect([bytes[0], bytes[cap - 1], bytes[cap], bytes.at(-1)]).toEqual([7, 7, 42, 42]);
  expect(vi.mocked(invoke).mock.calls.map((c) => c[1])).toEqual([
    { token: 'pages', offset: 10, count: cap },
    { token: 'pages', offset: cap + 10, count: 27 },
  ]);
});

it('stops outstanding reads when the viewer closes or a file changes', async () => {
  const fail = vi.fn();
  const update = vi.fn();
  const closed = new PdfRanges('previous', 400, fail);
  closed.transportReady(update);
  vi.mocked(invoke)
    .mockResolvedValueOnce(new ArrayBuffer(40))
    .mockResolvedValueOnce(new ArrayBuffer(2));
  closed.requestDataRange(0, 40);
  closed.abort();
  const changed = new PdfRanges('current', 400, fail);
  changed.transportReady(update);
  changed.requestDataRange(0, 40);
  await vi.waitFor(() => expect(fail).toHaveBeenCalledWith('PDF changed during preview.'));
  changed.requestDataRange(120, 160);
  expect(update).not.toHaveBeenCalled();
  expect(invoke).toHaveBeenCalledTimes(2);
});

it.each([
  [-1, 100],
  [0, 0],
  [0, 501],
  [0.3, 50],
  [40, NaN],
])('rejects invalid PDF range %s to %s', async (start, end) => {
  const fail = vi.fn();
  const range = new PdfRanges('invalid', 500, fail);
  range.requestDataRange(start, end);
  await vi.waitFor(() => expect(fail).toHaveBeenCalledWith('Invalid or oversized PDF range.'));
  expect(invoke).not.toHaveBeenCalled();
});
