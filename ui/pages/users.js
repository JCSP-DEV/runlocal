// System users of a server, and users of the panel.
async function systemUsers() {
  const admin = me.role === 'admin', [list, people] = await Promise.all([api('GET', 'system-users'), admin ? api('GET', 'users') : []]);
  const create = () => dialog('Create system user', form([field('Name', 'name', '', { required: true, pattern: '[a-z][a-z0-9\\-]*[a-z0-9]', maxlength: 30, hint: 'Lowercase, digits and hyphens.' }), h('p', { class: 'muted wide' }, 'It has no password: to sign in as it, add a key in SSH keys.')], 'Create system user', (d) => api('POST', 'system-users', d), { done: 'System user created' }));
  const drop = (n) => dialog(`Delete system user ${n}`, h('p', {}, `Its folder /home/${n}, with everything in it, and its SSH keys are deleted too.`), form([field(`Type ${n} to confirm`, 'confirm', '', { required: true })], 'Delete system user', (d) => api('DELETE', 'system-users/' + n, d), { done: 'Deleted', danger: true }));
  const developers = (u) => people.filter((p) => p.role === 'developer' && p.apps.some((a) => u.apps.includes(a)) && !u.apps.every((a) => p.apps.includes(a))).map((p) => p.name);
  return [head('System users'), section(null,
    h('p', { class: 'muted' }, 'The Linux users of this server that own the web apps. They have no password: they sign in with SSH keys.'),
    h('p', { class: 'note' }, 'Web apps of the same user are not isolated: the code of one can read and change the others, and so can a developer who works on just one. Put them in different users to keep them apart.'),
    listing(['User', 'Web apps', 'Folder', ''], list.sort((a, b) => b.default - a.default).map((u) => { const reach = developers(u); return row([h('code', {}, u.name), u.default && [' ', tag('Default')], !u.shared && h('small', { class: 'muted' }, 'From an older version: only for its web app')], [u.apps.length ? h('span', {}, u.apps.map((a, i) => [i > 0 && ', ', h('a', { href: '#/apps/' + a }, a)])) : h('span', { class: 'muted' }, 'None'), reach.length > 0 && h('small', { class: 'warn' }, `${reach.join(', ')} can reach all of them, with only some assigned`)], h('code', {}, u.shared ? `/home/${u.name}/webapps` : `/home/${u.name}/app`),
      end(admin && [h('a', { class: 'button', href: '#/keys/access' }, 'SSH keys'), ' ', u.shared && !u.default && h('button', { type: 'button', class: 'danger', disabled: u.apps.length > 0, title: u.apps.length > 0 && 'Delete its web apps first', onclick: () => drop(u.name) }, 'Delete')])); }), '', admin && h('button', { type: 'button', class: 'main', onclick: create }, 'Create system user')))];
}

const ROLES = { admin: ['Admin', 'everything, including the server, its security and the users'], manager: ['Manager', 'all web apps and databases, but not the server'], developer: ['Developer', 'deploys and works on the assigned web apps'], viewer: ['Viewer', 'sees the assigned web apps and their logs, changes nothing'] };
async function users() {
  const [list, apps] = await Promise.all([api('GET', 'users'), api('GET', 'apps')]);
  const edit = (u) => {
    const f = form([u ? h('p', { class: 'wide' }, u.name) : field('User', 'name', '', { required: true, hint: 'An email or a name.' }), field('Role', 'role', u?.role || 'developer', { options: Object.entries(ROLES).map(([k, [name, d]]) => [k, `${tr(name)}: ${tr(d)}`]), class: 'wide' }),
      field(u ? 'New password' : 'Password', 'password', u ? '' : randomPassword(), { type: u ? 'password' : 'text', class: !u && 'secret', minlength: 12, required: !u, hint: u ? 'Leave empty to keep the current one.' : 'At least 12 characters. You can write another one.', autocomplete: 'new-password' }),
      h('fieldset', { class: 'wide' }, h('legend', {}, 'Assigned web apps (developers and viewers)'), apps.length ? apps.map((a) => field(a.name, 'app:' + a.name, u?.apps.includes(a.name), { type: 'checkbox' })) : 'There are no web apps yet.')], u ? 'Save' : 'Create user',
    async (d) => { const body = { name: d.name, role: d.role, password: d.password, apps: apps.map((a) => a.name).filter((n) => d['app:' + n]) }; if (u) return api('PATCH', 'users/' + u.id, body); await api('POST', 'users', body); credentials(`${d.name} can sign in`, 'Send these details over a safe channel. The password will not be shown again.', [['Address', server ? `https://${serverInfo().address}:8443` : location.origin], ['User', d.name], ['Password', d.password]]); }, { done: u ? 'Saved' : null });
    // A developer runs code as the system user, which reaches all its web apps.
    const warning = h('p', { class: 'note wide', role: 'status', hidden: true });
    const warn = () => {
      const on = (a) => f.elements['app:' + a.name].checked, more = f.elements.role.value === 'developer' ? apps.filter((a) => !on(a) && apps.some((b) => b.owner === a.owner && on(b))) : [];
      warning.hidden = !more.length;
      warning.textContent = tr(`This developer will also be able to reach ${more.map((a) => a.name).join(', ')}: they share a system user with an assigned web app, and its code runs as that user. To avoid it, keep them in different system users.`);
    };
    f.addEventListener('change', warn);
    f.querySelector('.row.wide').before(warning);
    warn();
    dialog(u ? 'Edit user' : 'Create user', f);
  };
  return [head(onServer ? `Users of ${serverInfo().name}` : 'Users'), section(null, listing(['User', 'Role', 'Web apps', ''], list.map((u) => row(raw(u.name), ROLES[u.role][0], u.role === 'admin' || u.role === 'manager' ? 'All' : u.apps.join(', ') || 'None',
    end(h('button', { onclick: () => edit(u) }, 'Edit'), ' ', (server || u.name !== me.name) && btn('Delete', () => api('DELETE', 'users/' + u.id), { class: 'danger', confirm: `Delete ${u.name}?`, done: 'Deleted' })))), '', h('button', { type: 'button', class: 'main', onclick: () => edit() }, 'Create user')))];
}
function account() {
  return [head('My account'), section(null, h('p', {}, 'Signed in as ', h('b', {}, raw(me.name)), '. ', h('span', { class: 'muted' }, `Role: ${tr(ROLES[me.role][0])} (${ROLES[me.role][1]}).`))), section('Language', h('p', { class: 'muted' }, 'It is kept in this browser.'), h('div', { class: 'grid' }, languagePicker())), section('Change password', form([field('Current', 'current', '', { type: 'password', required: true, autocomplete: 'current-password' }), field('New', 'new', '', { type: 'password', required: true, minlength: 12, hint: 'At least 12 characters. You will have to sign in again.', autocomplete: 'new-password' })], 'Change password', (d) => api('POST', 'password', d)))];
}
