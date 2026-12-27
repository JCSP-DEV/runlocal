'use strict';
// The NGINX config of a web app: a list of files, each with a type that says where it goes.

// The generated file, in the order of `vhost` in src/apps/config.rs.
const nginxPlaces = (kind) => [
  ['location.http'], ['', 'server {'], ['headers', '    '], ['location.main-before', '    '],
  ['', '    location / {'], ['location.root', '        '], kind === 'proxy' && ['location.proxy', '        '], ['', '    }'],
  ...[['favicon', '= /favicon.ico'], ['html', '~* \\.html?$'], ['static', '~* \\.(css|js|png|…)$']].flatMap(([t, place]) => [['', `    location ${place} {`], [`location.${t}`, '        '], ['', '    }']]),
  ...(kind === 'php' ? [['', '    location ~ \\.php$ {'], ['location.proxy', '        '], ['', '    }']] : []),
  ['location.main', '    '], ['', '}'],
].filter(Boolean);
const nginxMap = (kind, type) => h('pre', {}, nginxPlaces(kind).map(([t, text]) => (t ? [text || '', h(t === type ? 'mark' : 'span', { class: t !== type && 'muted' }, t), '\n'] : `${text}\n`)));

async function nginxPage(a, url, open, base) {
  const data = await api('GET', url + '/nginx');
  const back = () => { location.hash = `${base}/configs`; };
  const found = data.configs.find((c) => String(c.id) === open);
  if (open === 'new' || found) return nginxForm(a, url, data, found, back);
  const change = (c, body, done, text) => btn(text, () => api('PATCH', `${url}/nginx/${c.id}`, body), { done, label: `${text} ${c.type}.${c.name}` });
  return {
    configs: section('NGINX config', h('div', { class: 'head' }, h('p', { class: 'muted' }, 'Your own rules for this web app. Each file is tested before it is applied: if nginx rejects it, nothing changes. Those of the same type go in alphabetical order.'),
      h('a', { class: 'button main', href: `${base}/new` }, 'Add a new config')),
    table(['File', 'Type', 'Status', 'Last update', ''], data.configs.map((c) => row(wrap(h('a', { href: `${base}/${c.id}` }, `${c.name}.conf`)), h('code', {}, c.type), c.enabled ? tag('On', 'ok') : tag('Off'), when(c.updated),
      end(h('a', { class: 'button', href: `${base}/${c.id}` }, 'Edit'), ' ', change(c, { enabled: !c.enabled }, c.enabled ? 'Turned off' : 'Turned on', c.enabled ? 'Turn off' : 'Turn on'), ' ',
        btn('Delete', () => api('DELETE', `${url}/nginx/${c.id}`), { class: 'danger', confirm: `Delete ${c.name}.conf?`, done: 'Deleted' })))), 'None yet. Start from one of the predefined configs or write your own.')),
    templates: section('My templates', h('p', { class: 'muted' }, 'Configs you have saved to use again in any web app of this server. Changing or deleting one does not affect the web apps that already use it.'),
      table(['Name', 'Type', 'Content', ''], data.saved.map((t) => row(wrap(t.name), h('code', {}, t.type), wrap(h('details', {}, h('summary', {}, 'Show'), h('pre', {}, t.text))), end(btn('Delete', () => api('DELETE', 'nginx-templates/' + t.id), { class: 'danger', confirm: `Delete the template ${t.name}?`, done: 'Deleted' })))), 'None yet. Open a config and choose “Save as template”.')),
  };
}

function nginxForm(a, url, data, old, back) {
  const parts = h('div', { class: 'wide parts' }), about = h('p', { class: 'note wide', hidden: true });
  let shown = [];
  const checkAll = async () => {
    const r = await api('POST', url + '/nginx/check', old ? { id: old.id, ...shown[0].read() } : { configs: shown.map((p) => p.read()) });
    const of = (list, i) => list.filter((x) => (x.config ?? 0) === i);
    shown.forEach((p, i) => p.show({ problems: of(r.problems, i), warnings: of(r.warnings, i) }));
    return r.problems;
  };
  const part = (c, many) => {
    const help = h('small'), where = h('div'), out = h('div', { class: 'checked', role: 'status', hidden: true });
    const type = h('select', { onchange: () => explain() }, data.types.map((t) => h('option', { value: t.type, selected: t.type === c.type }, t.type)));
    const name = h('input', { value: c.name, required: true, maxlength: 60, pattern: '[a-z0-9_\\-]+', autocomplete: 'off', title: 'Lowercase letters, numbers, hyphens and underscores', placeholder: 'my-rules' });
    const code = editor({ label: 'Config content', value: c.text, mode: 'nginx', tools: btn('Check', checkAll, { stay: true, done: null }) });
    const explain = () => { help.textContent = tr(data.types.find((t) => t.type === type.value)?.help || ''); where.replaceChildren(nginxMap(a.type, type.value)); };
    const keep = () => { dialog('Save as template', form([field('Name', 'name', name.value, { required: true, maxlength: 60, hint: 'With the name of an existing one, it is replaced.' })], 'Save template', (d) => api('POST', 'nginx-templates', { name: d.name, type: type.value, text: code.area.value }), { done: 'Template saved', stay: true })); };
    code.append(out); // inside, so that it can also be seen when it takes the whole window
    explain();
    return {
      read: () => ({ type: type.value, name: name.value, text: code.area.value, enabled: old ? old.enabled : true }),
      show: (r) => { out.hidden = false; out.replaceChildren(findings(code.area, r)); },
      el: h(many ? 'fieldset' : 'div', { class: 'grid' }, many && h('legend', {}, `File ${many}`),
        h('label', {}, 'Type', type, help), h('label', {}, 'Config name', h('span', { class: 'affix' }, name, h('span', {}, '.conf')), h('small', {}, 'Only to find it in the list.')),
        h('details', { class: 'wide' }, h('summary', {}, 'Where it goes in the file of the site'), where), code,
        h('div', { class: 'row wide' }, h('button', { type: 'button', onclick: () => (code.area.value.trim() ? keep() : toast('Write some directives first.', 'warn')) }, 'Save as template'))),
    };
  };
  const draw = (list) => { shown = list.map((c, i) => part(c, list.length > 1 && `${i + 1} of ${list.length}`)); parts.replaceChildren(...shown.map((p) => p.el)); };
  const own = { type: 'location.main', name: '', text: '' };
  const ready = [...data.templates, ...data.saved.map((t) => ({ group: 'My templates', title: t.name, help: 'One of your own templates.', configs: [{ type: t.type, name: t.name.toLowerCase().replace(/[^a-z0-9_-]+/g, '-'), text: t.text }] }))];
  const groups = [...new Set(ready.map((t) => t.group))];
  let drawn = '';
  const written = () => JSON.stringify(shown.map((p) => p.read()));
  const choose = h('select', { onchange: async () => {
    if (written() !== drawn && !await sure('Replace what you have written with this one?', 'Replace')) { choose.value = choose.last; return; }
    const t = ready[choose.value];
    choose.last = choose.value;
    about.hidden = !t;
    about.textContent = t ? tr(t.help) : '';
    draw(t ? t.configs : [own]);
    drawn = written();
  } }, h('option', { value: '' }, 'I will write my own'), groups.map((g) => h('optgroup', { label: g }, ready.map((t, i) => t.group === g && h('option', { value: i }, t.title)))));
  choose.last = '';
  draw([old || own]);
  drawn = written();
  return { form: section(old ? `Edit ${old.name}.conf` : 'Create NGINX config', form([
    !old && h('label', { class: 'wide' }, 'Predefined config', choose, h('small', {}, 'Optional. It fills in the form and you can change everything before creating it.')), about, parts,
    h('details', { class: 'wide' }, h('summary', {}, 'Variables you can use'), h('p', { class: 'muted' }, 'They are replaced when the file of the site is written, so clones and changes of domain need nothing.'), facts(data.variables.map(([k, v]) => [h('code', {}, k), v]))),
  ], old ? 'Save config' : 'Create config', async () => {
    // Here first, so that the error shows on its line.
    const [wrong] = await checkAll();
    if (wrong) throw new Error(`Nothing was changed. ${wrong.line ? `Line ${wrong.line}: ` : ''}${wrong.text}`);
    await (old ? api('PATCH', `${url}/nginx/${old.id}`, shown[0].read()) : api('POST', url + '/nginx', { configs: shown.map((p) => p.read()) }));
    back();
  }, { done: old ? 'Config saved' : 'Config created', extra: h('button', { type: 'button', onclick: back }, 'Cancel') })) };
}
