// Validate, then change whitespace only. Re-serializing an object would round
// large integers, coalesce duplicate keys, and discard original escape forms.
export function formatJson(value: string): string {
  JSON.parse(value);
  let out = '',
    depth = 0,
    previous = '';
  const newline = () => {
    if (depth > 300 || out.length > 64 * 1024 * 1024)
      throw new Error('The formatted document would be too large.');
    out += '\n' + '  '.repeat(depth);
  };
  for (let i = 0; i < value.length;) {
    const c = value[i];
    if (c === ' ' || c === '\t' || c === '\n' || c === '\r') {
      i++;
      continue;
    }
    const closing = c === '}' || c === ']';
    const opened = previous === '[' || previous === '{';
    if (closing) depth--;
    if (closing ? !opened : opened || previous === ',') newline();
    if (c === '"') {
      const start = i++;
      while (i < value.length) {
        const unit = value[i++];
        if (unit === '\\') i++;
        else if (unit === '"') break;
      }
      out += value.slice(start, i);
    } else {
      out += c === ':' ? ': ' : c;
      i++;
    }
    if (c === '{' || c === '[') depth++;
    previous = c;
  }
  return out + (value.endsWith('\n') ? '\n' : '');
}
