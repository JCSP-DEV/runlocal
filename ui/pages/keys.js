// SSH keys.
// ssh-ed25519 AAAA… alias, with or without options before
const aliasOf = (k) => { const alias = k.replace(/^.*?AAAA\S+\s*/, ''); return alias ? raw(alias) : h('span', { class: 'muted' }, 'No alias'); };
const shortKey = (k) => { const [type, blob = ''] = k.slice(Math.max(0, k.search(/\S+ AAAA/))).split(/\s+/); return h('code', { title: k }, `${type} …${blob.slice(-12)}`); };
const until = (k) => { const m = k.match(/^expiry-time="(\d{4})(\d\d)(\d\d)(\d\d)(\d\d)(Z?)"/); return m ? tag(`Until ${m[4]}:${m[5]}${m[6] ? ' UTC' : ', time of the server'}, ${m[3]}/${m[2]}`, 'warn') : 'Always'; };

const keyAdded = (user) => credentials('Key added', 'From the computer that has the private key:', sshCommands(user));
async function keysPage(tab) {
  const [library, access] = await Promise.all([api('GET', 'keys', undefined, ''), onServer && api('GET', 'ssh-access')]);
  const blob = (k) => k.split(/\s+/).find((w) => w.startsWith('AAAA')) || k;
  if (!onServer) return [head('Saved SSH keys'), section('Saved keys', h('p', { class: 'muted' }, 'Public keys of your team, to use them on any server. Being here does not give access to anything: add them in the SSH keys of each server.'),
    listing(['Alias', 'Key', ''], library.map((k) => row(raw(k.name), shortKey(k.key), end(btn('Delete', () => api('DELETE', 'keys/' + k.id, undefined, ''), { class: 'danger', confirm: `Delete ${k.name} from this list? It keeps its access to the servers where you added it: remove it there too.`, done: 'Deleted' })))), 'No keys yet.',
      creator('Save a key', () => form([field('Alias', 'name', '', { required: true, maxlength: 60, placeholder: 'Ana’s laptop' }), field('Public key', 'key', '', { required: true, class: 'wide', placeholder: 'ssh-ed25519 AAAA…' })], 'Save key', (d) => api('POST', 'keys', d, '')))))];
  const saved = (k) => library.find((l) => blob(l.key) === blob(k));
  const label = ({ user, apps = [] }) => (user === 'root' ? 'root (the whole server)' : `${user} (${apps.length ? apps.join(', ') : 'no web apps yet'})`);
  const order = [...access.users].sort((a, b) => (b.user === 'runlocal') - (a.user === 'runlocal'));
  const make = () => {
    const add = form([library.length > 0 && field('Saved key', 'saved', '', { options: [['', 'None: write a new one'], ...library.map((k) => [k.id, k.name])], class: 'wide' }),
    field('Alias', 'name', '', { required: true, maxlength: 60, placeholder: 'Ana’s laptop' }), field('User', 'user', 'runlocal', { options: order.map((u) => [u.user, label(u)]), hint: 'Who signs in with it. root can do anything on the server.' }),
    field('Public key', 'key', '', { required: true, class: 'wide', placeholder: 'ssh-ed25519 AAAA…' }),
    field('Only for the next 12 hours', 'temporary', false, { type: 'checkbox' }), field('Also keep it in Saved keys, to use it on other servers', 'keep', false, { type: 'checkbox' })], 'Add key', async (d) => {
    await api('POST', 'ssh-access', d);
    if (d.keep && !saved(d.key)) await api('POST', 'keys', d, '').catch((e) => { throw new Error(`The key was added, but not saved for other servers: ${e.message}`); });
    keyAdded(d.user);
  }, { done: null });
  if (add.elements.saved) add.elements.saved.onchange = (e) => { const k = library.find((l) => String(l.id) === e.target.value); add.elements.name.value = k?.name || ''; add.elements.key.value = k?.key || ''; };
    return add;
  };
  return [head('SSH keys'), section(null, access.root_login === 'no' && h('p', { class: 'muted' }, 'This server does not let root sign in. You can change it in ', h('a', { href: '#/security/ssh' }, 'Security'), '.'),
    listing(['Alias', 'User', 'Key', 'Valid', ''], access.users.flatMap((u) => u.keys.map((k) => row(aliasOf(k), h('code', {}, u.user), shortKey(k), until(k), end(btn('Remove', () => api('DELETE', 'ssh-access', { user: u.user, key: k }), { class: 'danger', confirm: `This key will no longer be able to sign in as ${u.user}. Sessions already open stay open.`, done: 'Removed' }))))), 'No key can connect to this server yet. Add yours to sign in over SSH and SFTP.', creator('Add SSH key', make)))];
}
