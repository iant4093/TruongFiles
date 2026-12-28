// Tauri replaces this element's nonce on each navigation. Read the DOM
// property (browsers deliberately hide the value of the nonce attribute).
export function windowStyleNonce(doc: Document = document) {
  return doc.querySelector<HTMLStyleElement>('head > style#window-style')?.nonce || '';
}

// xterm's DOM renderer and viewport create styles dynamically. Use its
// documentOverride hook so only styles created by this renderer inherit
// our CSP nonce. Leave the webview's own Document and other scripts alone.
export function terminalDocument(doc: Document = document): Document {
  const nonce = windowStyleNonce(doc);
  if (!nonce) return doc;
  const create = (tag: string, options?: ElementCreationOptions) => {
    const element = doc.createElement(tag, options);
    if (element.tagName === 'STYLE') element.nonce = nonce;
    return element;
  };
  return new Proxy(doc, {
    get(target, key) {
      if (key === 'createElement') return create;
      const value = Reflect.get(target, key, target);
      return typeof value === 'function' && key !== 'constructor' ? value.bind(target) : value;
    },
  });
}
