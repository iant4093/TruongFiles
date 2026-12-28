import type { Extension } from '@codemirror/state';

export const modes: Record<string, () => Promise<Extension>> = {
  'Plain text': async () => [],
  JavaScript: async () => (await import('@codemirror/lang-javascript')).javascript({ jsx: true }),
  TypeScript: async () =>
    (await import('@codemirror/lang-javascript')).javascript({ typescript: true, jsx: true }),
  JSON: async () => (await import('@codemirror/lang-json')).json(),
  Markdown: async () => (await import('@codemirror/lang-markdown')).markdown(),
  HTML: async () => (await import('@codemirror/lang-html')).html(),
  CSS: async () => (await import('@codemirror/lang-css')).css(),
  XML: async () => (await import('@codemirror/lang-xml')).xml(),
  SQL: async () => (await import('@codemirror/lang-sql')).sql(),
  YAML: async () => (await import('@codemirror/lang-yaml')).yaml(),
  Python: async () => (await import('@codemirror/lang-python')).python(),
  Rust: async () => (await import('@codemirror/lang-rust')).rust(),
  'C++': async () => (await import('@codemirror/lang-cpp')).cpp(),
};
