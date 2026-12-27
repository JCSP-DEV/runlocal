'use strict';
// The code editor: a real textarea, so that undo, selection, forms and phones work as always, over a layer
// that paints the same text in colours. editor({ label, name, value, mode, hint, tools, rows }) returns the
// element; `.area` is the textarea and `.area.mark(problems)` points out lines until the text changes.

// Each mode is a list of [class, expression]; the first that matches wins. No match: plain text.
const STRINGS = /"(?:\\[^]|[^"\\])*"?|'(?:\\[^]|[^'\\])*'?/;
const MODES = {
  nginx: [['note', /(?<![^\s;{}])#.*/], ['text', /(?<=[\s(])(?:"(?:\\[^]|[^"\\])*"?|'(?:\\[^]|[^'\\])*'?)/], ['name', /\$?\{\{\w*\}\}\w*|\$\{\w+\}|\$\w+/], ['word', /(?<=^[ \t]*|[;{}][ \t]*)[a-z_]\w*/], ['value', /(?<=\s)(?:\d+(?:ms|[smhdwMykKgG]|r\/[sm])?|on|off|all|last|break|permanent|always)(?=[\s;])/]],
  shell: [['note', /(?<=^|\s)#.*/], ['text', /"(?:\\[^]|[^"\\])*"?|'[^']*'?/], ['name', /\$\{[^}\n]*\}|\$\w+|\$[@#?*!$-]/], ['word', /(?<![\w./-])(?:if|then|elif|else|fi|for|while|until|do|done|case|esac|in|function|return|exit|export|local|set|cd|echo|source)(?![\w./-])/]],
  php: [['note', /\/\*[^]*?(?:\*\/|$(?![^]))|\/\/.*|(?<=^|\s)#(?!\[).*/], ['text', STRINGS], ['name', /\$\w+/], ['word', /<\?(?:php|=)?|\?>|\b(?:abstract|as|async|await|break|case|catch|class|const|continue|default|do|echo|else|elseif|export|extends|final|finally|fn|for|foreach|from|function|if|implements|import|include|include_once|interface|let|match|namespace|new|private|protected|public|readonly|require|require_once|return|static|switch|throw|trait|try|use|var|while|yield)\b/], ['value', /\b(?:true|false|null|undefined|\d+(?:\.\d+)?)\b/i]],
  ini: [['note', /^[ \t]*[;#].*/], ['word', /^[ \t]*(?:\[[^\]\n]*\]|[\w.-]+(?=\s*=))/], ['text', STRINGS], ['value', /(?<=[=\s])(?:on|off|yes|no|true|false|\d+[KMG]?)\b/i]],
  text: [],
};
const languageOf = (file) => (/\.(php|phtml|m?js|json)$/i.test(file) ? 'php' : /\.(sh|bash)$/i.test(file) ? 'shell' : /(\.ini|\.env[^/]*|\.user\.ini)$/i.test(file) ? 'ini' : /\.conf$/i.test(file) ? 'nginx' : 'text');

const TAB = '    ', PAIRS = { '}': '{', ')': '(', ']': '[' };
let editors = 0;

function editor({ label, name, value = '', mode = 'text', hint, tools, rows, placeholder }) {
  const id = `editor-${++editors}`, rules = MODES[mode];
  const area = h('textarea', { id, name, spellcheck: 'false', autocapitalize: 'off', autocorrect: 'off', autocomplete: 'off', wrap: 'off', placeholder, 'aria-describedby': `${id}-help` });
  const numbers = h('pre', { class: 'numbers', 'aria-hidden': 'true' }), paper = h('pre', { class: 'paper', 'aria-hidden': 'true' }), marks = h('div', { class: 'marks', 'aria-hidden': 'true' });
  const said = h('span', { class: 'unseen', role: 'status' });
  let lines = [], brackets = [], leaving = false;

  // --- Painting ---
  // Pieces of each line, as [class, text]. Past this size, colours would make typing slow.
  function read(text) {
    const out = [[]];
    brackets = [];
    const put = (kind, piece, at) => {
      if (!kind || kind === 'word') for (let i = 0; i < piece.length; i++) if ('{}()[]'.includes(piece[i])) brackets.push([at + i, piece[i]]);
      piece.split('\n').forEach((part, i) => { if (i) out.push([]); if (part) out[out.length - 1].push([kind, part]); });
    };
    let from = 0;
    if (rules.length && text.length < 300000) {
      const all = new RegExp(rules.map(([, r]) => `(${r.source})`).join('|'), mode === 'nginx' || mode === 'shell' ? 'gm' : 'gim');
      for (const m of text.matchAll(all)) {
        if (!m[0]) continue;
        put('', text.slice(from, m.index), from);
        put(rules[m.slice(1).findIndex((g) => g !== undefined)][0], m[0], m.index);
        from = m.index + m[0].length;
      }
    }
    put('', text.slice(from), from);
    return out;
  }
  // Only the lines that changed are painted again.
  function paint() {
    const next = read(area.value).map((parts) => ({ parts, key: JSON.stringify(parts) }));
    let top = 0, end = 0;
    while (top < Math.min(lines.length, next.length) && lines[top].key === next[top].key) top++;
    while (end < Math.min(lines.length, next.length) - top && lines[lines.length - 1 - end].key === next[next.length - 1 - end].key) end++;
    for (let i = lines.length - end; i > top; i--) paper.children[i - 1].remove();
    const before = paper.children[top] || null;
    for (const { parts } of next.slice(top, next.length - end)) paper.insertBefore(h('div', {}, parts.length ? parts.map(([kind, text]) => (kind ? h('span', { class: kind }, text) : text)) : '\n'), before);
    if (next.length !== lines.length) {
      numbers.textContent = next.map((_, i) => i + 1).join('\n');
      box.style.setProperty('--digits', String(next.length).length);
    }
    lines = next;
    pair();
  }
  function scroll() {
    const move = `translate(${-area.scrollLeft}px, ${-area.scrollTop}px)`;
    paper.style.transform = marks.style.transform = move;
    numbers.style.transform = `translateY(${-area.scrollTop}px)`;
  }
  const place = (at) => { const before = area.value.slice(0, at), start = before.lastIndexOf('\n') + 1; let column = 0; for (const c of before.slice(start)) column += c === '\t' ? 4 - column % 4 : 1; return [before.split('\n').length, column]; };
  function pair() {
    marks.querySelectorAll('i').forEach((m) => m.remove());
    const at = area.selectionStart;
    if (document.activeElement !== area || at !== area.selectionEnd) return;
    const mine = brackets.findIndex(([p]) => p === at - 1 || p === at);
    if (mine < 0) return;
    const opens = '{(['.includes(brackets[mine][1]), step = opens ? 1 : -1, stack = [];
    let other = -1;
    for (let i = mine; i >= 0 && i < brackets.length; i += step) {
      const c = brackets[i][1];
      if ('{(['.includes(c) === opens) stack.push(c);
      else { const last = stack.pop(); if ((opens ? PAIRS[c] === last : PAIRS[last] === c) && !stack.length) other = i; if (!stack.length) break; }
    }
    for (const i of other < 0 ? [mine] : [mine, other]) {
      const [line, column] = place(brackets[i][0]);
      marks.append(h('i', { class: other < 0 && 'alone', style: `top:calc(${line - 1} * var(--row));left:${column}ch` }));
    }
  }
  area.mark = (problems) => {
    marks.querySelectorAll('b').forEach((m) => m.remove());
    for (const p of problems) if (p.line) marks.append(h('b', { style: `top:calc(${p.line - 1} * var(--row))` }));
    area.setAttribute('aria-invalid', String(problems.length > 0));
  };

  // --- Writing ---
  // This way what the editor writes can be undone like anything else. The rest is for browsers that take it away.
  function write(from, to, text, caret = from + text.length, until = caret) {
    area.setSelectionRange(from, to);
    if (!(text ? document.execCommand('insertText', false, text) : from === to || document.execCommand('delete'))) { area.setRangeText(text, from, to, 'end'); area.dispatchEvent(new Event('input', { bubbles: true })); }
    area.setSelectionRange(caret, until);
  }
  function indent(back) {
    const { value: text, selectionStart: from, selectionEnd: to } = area;
    if (from === to && !back) return write(from, to, TAB.slice((from - text.lastIndexOf('\n', from - 1) - 1) % 4));
    const start = text.lastIndexOf('\n', from - 1) + 1, last = to > from && text[to - 1] === '\n' ? to - 1 : to, end = (text.indexOf('\n', last) + 1 || text.length + 1) - 1;
    const old = text.slice(start, end).split('\n'), changed = old.map((l) => (back ? l.replace(/^(\t| {1,4})/, '') : l && TAB + l));
    const first = changed[0].length - old[0].length, all = changed.join('\n');
    if (all !== text.slice(start, end)) write(start, end, all, from === to ? Math.max(start, from + first) : start, from === to ? Math.max(start, from + first) : start + all.length);
  }
  area.addEventListener('keydown', (e) => {
    if (e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
    const { value: text, selectionStart: from, selectionEnd: to } = area, before = text.slice(text.lastIndexOf('\n', from - 1) + 1, from);
    const done = () => e.preventDefault(), pad = before.match(/^[ \t]*/)[0], braces = mode !== 'text' && mode !== 'ini';
    if (e.key === 'Escape' && !leaving) { done(); e.stopPropagation(); leaving = true; said.textContent = tr('Press Tab to leave the editor.'); return; }
    if (e.key === 'Shift') return;
    const left = leaving;
    leaving = false;
    said.textContent = '';
    if (e.key === 'Tab') { if (!left) { done(); indent(e.shiftKey); } }
    else if (e.key === 'Enter' && !e.shiftKey) {
      done();
      const opens = braces && /\{\s*$/.test(before), closes = opens && text[to] === '}', line = `\n${pad}${opens ? TAB : ''}`;
      write(from, to, closes ? `${line}\n${pad}` : line, from + line.length);
    } else if (!braces) return;
    else if (e.key === '{' && from === to && /^(\s|$)/.test(text.slice(to, to + 1))) { done(); write(from, to, '{}', from + 1); }
    else if (e.key === '}' && from === to && text[from] === '}') { done(); area.setSelectionRange(from + 1, from + 1); }
    else if (e.key === '}' && from === to && before && !before.trim()) { done(); const cut = before.replace(/(\t| {1,4})$/, ''); write(from - before.length, to, `${cut}}`); }
    else if (e.key === 'Backspace' && from === to && text.slice(from - 1, from + 1) === '{}') { done(); write(from - 1, from + 1, ''); }
  });
  area.addEventListener('input', () => { area.mark([]); paint(); scroll(); });
  area.addEventListener('scroll', scroll, { passive: true });
  area.addEventListener('blur', () => { leaving = false; pair(); });
  for (const name of ['focus', 'keyup', 'pointerup', 'select']) area.addEventListener(name, pair);
  // Whoever writes in the textarea from code does not have to know about the layer.
  const own = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value');
  Object.defineProperty(area, 'value', { get: () => own.get.call(area), set: (v) => { own.set.call(area, v); area.mark([]); paint(); scroll(); } });

  // --- The whole window ---
  // A popover goes over everything, dialogs included, without moving the element, which would lose the undo history.
  const size = h('button', { type: 'button', 'aria-pressed': 'false', onclick: () => fill(!box.hasAttribute('popover')) }, 'Maximize');
  function fill(on) {
    if (on) { box.setAttribute('popover', 'manual'); box.showPopover(); } else { if (box.contains(toasts)) document.body.append(toasts); box.removeAttribute('popover'); }
    size.textContent = tr(on ? 'Exit full window' : 'Maximize');
    size.setAttribute('aria-pressed', String(on));
    area.focus();
    scroll();
  }
  const box = h('div', { class: 'editor wide', onkeydown: (e) => { if (e.key === 'Escape' && box.hasAttribute('popover')) { e.preventDefault(); e.stopPropagation(); fill(false); } } },
    h('div', { class: 'bar' }, h('label', { for: id }, label), h('div', { class: 'row' }, tools, size)),
    h('div', { class: 'pane' }, h('div', { class: 'gutter' }, numbers), h('div', { class: 'sheet' }, area, marks, paper)),
    said, h('small', { id: `${id}-help` }, hint && `${hint} `, 'Tab indents. To leave with the keyboard, press Esc and then Tab.'));
  own.set.call(area, value);
  paint();
  area.rows = rows || Math.min(28, Math.max(10, lines.length + 1));
  box.area = area;
  return box;
}
