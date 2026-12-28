import type { ContextMenuItem } from '../components/ContextMenu';

// An editor supplies its own menu on mount. File browsing does not load any
// CodeMirror code until a text document is actually opened.
const menus = new WeakMap<Element, () => ContextMenuItem[]>();
export function bindEditorMenu(element: Element, items: () => ContextMenuItem[]) {
  menus.set(element, items);
  return () => menus.delete(element);
}
export function editorMenu(target: Element) {
  const node = target.closest('.cm-editor');
  return node ? menus.get(node)?.() : undefined;
}
