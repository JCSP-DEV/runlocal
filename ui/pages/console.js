// A terminal of the server. It closes on leaving the page.
async function consolePage() {
  const users = (await api('GET', 'system-users')).map((u) => u.name), screen = h('div', { class: 'terminal' }), here = server, name = serverInfo().name;
  const start = section(null, h('p', { class: 'muted' }, 'A terminal on this server, without leaving the browser. It closes when you leave this page.'),
    form([field('Connect as', 'user', users.includes('runlocal') ? 'runlocal' : users[0], { options: [...users, ['root', 'root (can change anything)']] }), field('Your password of the panel', 'password', '', { type: 'password', required: true, autocomplete: 'current-password' })], 'Open console', (d) => open(d), { stay: true, done: null }));
  const box = section(null, h('div', { class: 'head' }, h('span', { class: 'muted', role: 'status' }), h('button', { type: 'button', onclick: () => stop() }, 'Close console')), screen);
  box.hidden = true;
  let stop = () => {};

  async function open({ user, password }) {
    if (!window.Terminal) {
      document.head.append(h('link', { rel: 'stylesheet', href: '/xterm.css' }));
      await new Promise((ok, bad) => document.head.append(h('script', { src: '/xterm.js', onload: ok, onerror: () => bad(new Error('The terminal could not be loaded.')) })));
    }
    const term = new Terminal({ cursorBlink: true, fontFamily: 'ui-monospace, Menlo, Consolas, monospace', fontSize: innerWidth < 760 ? 11 : 14, scrollback: 5000 }), fit = new FitAddon.FitAddon(), leaving = new AbortController();
    term.loadAddon(fit);
    start.hidden = true; box.hidden = false;
    term.open(screen); fit.fit();
    const resized = new ResizeObserver(() => fit.fit());
    let ended = false;
    const end = (why) => {
      if (ended) return;
      ended = true; leaving.abort(); resized.disconnect(); removeEventListener('hashchange', left); term.dispose();
      box.hidden = true; start.hidden = false; start.querySelector('[name=password]').value = '';
      if (why) toast(why, 'bad');
    };
    const left = () => end();
    stop = left;
    try {
      const { id } = await api('POST', 'console', { user, password, cols: term.cols, rows: term.rows }, here), path = `console/${id}`;
      const res = await fetch(`/api/${here ? `@${here}/` : ''}${path}`, { headers: { Authorization: 'Bearer ' + localStorage.token }, signal: leaving.signal });
      if (!res.ok) throw new Error((await res.json()).error);
      // One request at a time, so that the keys arrive in order: what is typed meanwhile goes in the next one.
      let typed = '', size = null, sending = false;
      const send = async () => {
        if (sending) return;
        sending = true;
        try {
          while ((typed || size) && !ended) {
            const body = typed ? { data: typed } : size;
            if (typed) typed = ''; else size = null;
            await api('POST', path, body, here);
          }
        } catch (e) { end(e.message); } finally { sending = false; }
      };
      term.onData((data) => { typed += data; send(); });
      term.onResize(({ cols, rows }) => { size = { cols, rows }; send(); });
      resized.observe(screen);
      addEventListener('hashchange', left);
      box.querySelector('[role=status]').textContent = tr(`Connected to ${name} as ${user}`);
      term.focus();
      (async () => {
        try {
          for (const reader = res.body.getReader(); ;) {
            const { done, value } = await reader.read();
            if (done) break;
            term.write(value);
          }
          end();
        } catch (e) { end('The console was closed: the connection was lost.'); }
      })();
    } catch (e) { end(); throw e; }
  }
  return [head('Console'), start, box];
}
