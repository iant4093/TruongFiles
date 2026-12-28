import { formatJson } from '../../lib/formatJson';
self.onmessage = (event: MessageEvent<string>) => {
  try {
    self.postMessage({ text: formatJson(event.data) });
  } catch (e) {
    self.postMessage({ error: e instanceof Error ? e.message : 'Invalid JSON' });
  }
};
