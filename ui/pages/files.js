// The file manager.
async function download(what) {
  const { ticket } = await api('POST', 'ticket', what);
  location.href = '/api/download?ticket=' + ticket;
}
async function send(query, blob) {
  const res = await fetch(`/api/${server ? `@${server}/` : ''}upload?${query}`, { method: 'PUT', headers: { Authorization: 'Bearer ' + localStorage.token }, body: blob });
  const r = await res.json();
  if (r.error) throw new Error(r.error);
  return r.ok;
}
let fileSort = { by: 'name', down: false };
// How many files the server sends, and how many a browser draws without getting stuck.
const FILES_SENT = 20000, FILES_SHOWN = 1000;
async function files({ name: app, own_user }, path) {
  path = path || (own_user ? 'app' : '.');
  const op = (o, body) => api('POST', `apps/${app}/files/${o}`, body), join = (n) => `${path}/${n}`;
  const href = (p) => `#/apps/${app}/files/` + p.split('/').map(enc).join('/');
  const put = (target, blob) => send(`app=${app}&path=${enc(target)}`, blob);
  const edit = async (n) => {
    const text = await op('read', { path: join(n) }), code = editor({ label: 'Content', value: text, mode: languageOf(n), rows: 24 }), area = code.area;
    const testable = /\.(php|phtml|sh|bash|json)$/i.test(n), check = testable && checker('apps/' + app, area, () => ({ file: n, text: area.value }));
    const save = async () => {
      // If the check itself fails, the file can still be saved.
      const wrong = testable && (await api('POST', `apps/${app}/check`, { file: n, text: area.value }).catch(() => null))?.problems[0];
      if (wrong && !await sure(`Save it with an error? ${wrong.line ? `Line ${wrong.line}: ` : ''}${wrong.text}`, 'Save anyway', true)) throw new Error('Not saved.');
      await put(join(n), new Blob([area.value]));
      area.typed = false;
    };
    dialog(n, code, check && check.out, h('br'), h('div', { class: 'row' }, btn('Save file', save, { class: 'main' }), check && check.button));
  };
  const list = await op('list', { path }), partial = list.length >= FILES_SENT, parts = path.split('/').filter((p) => p && p !== '.'), chosen = new Set();
  const doing = h('span', { role: 'status' }, 'Upload files');
  const upload = h('label', { class: 'button' }, h('input', { type: 'file', multiple: true, class: 'unseen', 'aria-label': 'Upload files', onchange: async (e) => {
    const sent = [...e.target.files];
    e.target.disabled = true;
    for (const [i, f] of sent.entries()) { doing.textContent = tr(`Uploading ${i + 1} of ${sent.length}…`); await act(null, () => put(join(f.name), f), `${f.name} uploaded`); }
    render();
  } }), icon('upload'), doing);
  const each = async (names, fn) => { for (const n of names) await fn(n); };
  const word = (names) => names.length === 1 ? names[0] : `${names.length} items`;
  const ask = (title, label, value, go, done) => dialog(title, form([field(label, 'name', value, { required: true, class: 'wide', pattern: '[^\\/]+' })], title.split(' ')[0], (d) => go(d.name), { done }));
  // The same for one, from its menu, and for the ones that are ticked.
  const actions = (names) => [['Move', () => dialog(`Move ${word(names())}`, form([field('To the folder', 'to', path, { required: true, class: 'wide', hint: `From ${own_user ? 'the home of the web app, for example: app/public/images' : 'the folder of the web app, for example: public/images'}. It has to exist.` })], 'Move', (d) => each(names(), (n) => op('rename', { path: join(n), to: `${d.to.replace(/\/+$/, '')}/${n}` })), { done: 'Moved' }))],
    ['Permissions', () => dialog(`Permissions of ${word(names())}`, permissions(list.find((f) => names().includes(f.name)).mode.padStart(3, '0').slice(-3), (mode) => each(names(), (n) => op('chmod', { path: join(n), mode }))))],
    ['Compress', () => dialog(`Compress ${word(names())}`, form([field('Name of the archive', 'name', (names().length === 1 ? names()[0] : parts[parts.length - 1] || 'files') + '.zip', { required: true })], 'Compress', (d) => op('zip', { path, name: d.name, items: names() })))],
    ['Delete', async ({ currentTarget: b }) => { if (await sure(`Delete ${word(names())}? This cannot be undone.`, 'Delete', true)) { await act(b, () => each(names(), (n) => op('delete', { path: join(n) })), 'Deleted'); render(); } }, 'danger'],
  ].map(([t, onclick, cls]) => h('button', { type: 'button', class: cls, onclick }, t));
  const count = h('span', { class: 'muted', role: 'status' }), bar = h('div', { class: 'row picked', hidden: true }, count, actions(() => [...chosen]));
  const picked = () => { bar.hidden = !chosen.size; count.textContent = tr(`${chosen.size} selected`); };
  const pick = (n, on) => { on ? chosen.add(n) : chosen.delete(n); picked(); };
  const extract = (n) => dialog(`Extract ${n}`, form([field('Replace files that already exist', 'replace', false, { type: 'checkbox' })], 'Extract here', (d) => op('unzip', { path, name: n, replace: d.replace })));
  const archive = (n) => /\.(zip|tar|tgz|tar\.gz)$/i.test(n), hidden = list.filter((f) => f.name.startsWith('.')).length;
  const fileRow = (f) => {
    const open = f.dir ? h('a', { href: href(join(f.name)) }, raw(f.name)) : btn(f.name, () => archive(f.name) ? void extract(f.name) : edit(f.name), { stay: true, done: null, class: 'link', translate: 'no', label: `${archive(f.name) ? 'Extract' : 'Edit'} ${f.name}` });
    return row(h('input', { type: 'checkbox', checked: chosen.has(f.name), 'aria-label': `Select ${f.name}`, onchange: (e) => pick(f.name, e.target.checked) }), h('td', { class: 'wrap mono file' }, icon(f.dir ? 'files' : 'logs'), open), f.dir ? '' : bytes(f.size), h('code', {}, f.mode), h('td', { class: 'nowrap' }, new Date(f.mtime * 1000).toLocaleString(LOCALE)),
      end(menu(`Actions of ${f.name}`, f.dir ? h('a', { href: href(join(f.name)) }, 'Open') : [btn(archive(f.name) ? 'Extract' : 'Edit', () => archive(f.name) ? void extract(f.name) : edit(f.name), { stay: true, done: null }), btn('Download', () => download({ app, path: join(f.name) }), { stay: true, done: null })],
        h('button', { type: 'button', onclick: () => ask(`Rename ${f.name}`, 'New name', f.name, (n) => op('rename', { path: join(f.name), to: join(n) }), 'Renamed') }, 'Rename'), actions(() => [f.name]))));
  };
  const box = h('div'), search = h('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search in this folder', oninput: () => draw() });
  const show = h('input', { type: 'checkbox', checked: !!localStorage.hiddenFiles, onchange: () => { if (show.checked) localStorage.hiddenFiles = 1; else delete localStorage.hiddenFiles; draw(); } });
  const draw = () => {
    const q = search.value.toLowerCase(), found = list.filter((f) => (show.checked || !f.name.startsWith('.')) && f.name.toLowerCase().includes(q));
    const by = fileSort.by, value = (f) => by === 'mode' ? parseInt(f.mode, 8) : f[by];
    found.sort((a, b) => b.dir - a.dir || (fileSort.down ? -1 : 1) * (by === 'name' ? 0 : value(a) - value(b)) || (by === 'name' && fileSort.down ? -1 : 1) * a.name.localeCompare(b.name, 'en', { numeric: true }));
    const seen = found.slice(0, FILES_SHOWN);
    // What is not on the screen cannot stay ticked, or it would be deleted without seeing it.
    for (const n of [...chosen]) if (!seen.some((f) => f.name === n)) chosen.delete(n);
    picked();
    const all = h('input', { type: 'checkbox', 'aria-label': 'Select everything', checked: seen.length > 0 && seen.every((f) => chosen.has(f.name)), onchange: () => { for (const f of seen) all.checked ? chosen.add(f.name) : chosen.delete(f.name); draw(); box.querySelector('thead input').focus(); } });
    const columns = [['name', 'Name'], ['size', 'Size'], ['mode', 'Permissions'], ['mtime', 'Modified']];
    const sorts = columns.map(([k, t]) => h('button', { type: 'button', class: 'sort', 'data-label': t, onclick: () => { fileSort = { by: k, down: by === k && !fileSort.down }; draw(); box.querySelector(`[data-label=${t}].sort`).focus(); } }, t, by === k && icon(fileSort.down ? 'down' : 'up')));
    box.replaceChildren(...(seen.length ? [table([all, ...sorts, ''], seen.map(fileRow))] : [h('div', { class: 'muted empty' }, q ? 'Nothing matches that search.' : hidden && !show.checked ? [`This folder only has hidden files (${hidden}). `, h('button', { type: 'button', onclick: () => show.click() }, 'Show hidden files')] : 'Empty folder.')]),
      ...(seen.length && hidden && !show.checked ? [h('p', { class: 'muted after' }, `${hidden} hidden ${hidden === 1 ? 'file is' : 'files are'} not shown.`)] : []),
      ...(found.length > seen.length || partial ? [h('p', { class: 'muted after' }, `Only ${seen.length.toLocaleString(LOCALE)} files are shown${partial ? ` of the first ${FILES_SENT.toLocaleString(LOCALE)}. Use SFTP to see all of them` : `, of ${found.length.toLocaleString(LOCALE)}. Search to find the others`}.`)] : []));
    sorts.forEach((b, i) => b.closest('th')?.setAttribute('aria-sort', columns[i][0] !== by ? 'none' : fileSort.down ? 'descending' : 'ascending'));
  };
  draw();
  return section(null, h('div', { class: 'path mono', role: 'navigation', 'aria-label': 'Folder' }, h('a', { href: href('.') }, own_user ? 'home' : app), parts.filter((p) => p !== '.').map((p, i, every) => [' / ', h('a', { href: href(every.slice(0, i + 1).join('/')), 'aria-current': i === every.length - 1 && 'page' }, p)])),
    h('div', { class: 'tools' }, search, h('label', { class: 'check' }, show, 'Show hidden files'), h('div', { class: 'row' }, h('button', { type: 'button', onclick: () => ask('Create folder', 'Folder name', '', (n) => op('mkdir', { path: join(n) }), 'Folder created') }, 'New folder'),
      h('button', { type: 'button', onclick: () => ask('Create file', 'File name', '', (n) => { if (partial) throw new Error('This folder has too many files to know if there is already one with that name. Use SFTP.'); if (list.some((f) => f.name === n)) throw new Error('There is already something with that name.'); return put(join(n), new Blob([''])); }, 'File created') }, 'New file'), upload)), bar, box);
}
function permissions(mode, save) {
  const who = ['Owner', 'Group', 'Everyone'], bits = [[4, 'Read'], [2, 'Write'], [1, 'Execute']];
  return form([h('div', { class: 'wide thirds' }, who.map((w, i) => h('fieldset', {}, h('legend', {}, w), bits.map(([b, t]) => field(t, `${i}${b}`, Number(mode[i]) & b, { type: 'checkbox' }))))),
    h('p', { class: 'muted wide' }, 'Usual values: 644 for files, 755 for folders. To open a folder you need Execute. It does not change what is inside folders.')], 'Save',
  (d) => save(who.map((_, i) => bits.reduce((n, [b]) => n + (d[`${i}${b}`] ? b : 0), 0)).join('')));
}
