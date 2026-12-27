// The language of the panel. The code is written in English, and ui/lang/xx.json has each text and its translation:
// {1}, {2}… stand for what changes (names, numbers). A text that is missing there is shown in English.
const LANGUAGES = { en: 'English', es: 'Español', fr: 'Français', de: 'Deutsch', it: 'Italiano', pt: 'Português (Brasil)' };
// The one chosen in this browser or, if there is none, the first of its own that the panel has.
const lang = localStorage.lang in LANGUAGES ? localStorage.lang : navigator.languages.map((l) => l.slice(0, 2)).find((l) => l in LANGUAGES) || 'en';
const LOCALE = { en: 'en-GB', pt: 'pt-BR' }[lang] || lang;
const texts = new Map();
let patterns = [];

function tr(text) {
  const key = typeof text === 'string' ? text.trim() : '';
  if (!texts.size || !/[a-z]{2}/i.test(key)) return text;
  let found = texts.get(key);
  if (found === undefined) {
    found = key;
    for (const [pattern, translation] of patterns) {
      const parts = key.match(pattern);
      // What is filled in can be another text, such as the reason of an error. A single word with a capital is somebody's name for something.
      if (parts) { found = translation.replace(/\{(\d)\}/g, (_, n) => (/^[a-z]|\s/.test(parts[n]) ? tr(parts[n]) : parts[n])); break; }
    }
    if (texts.size > 9000) for (const [k] of patterns.seen) texts.delete(k), patterns.seen.delete(k);
    patterns.seen.set(key); texts.set(key, found);
  }
  return found === key ? text : text.replace(key, () => found);
}
// Names that people have chosen, which are never translated.
const raw = (text) => document.createTextNode(text);

async function loadLanguage() {
  document.documentElement.lang = lang;
  if (lang === 'en') return;
  try {
    for (const [k, v] of Object.entries(await (await fetch(`/lang/${lang}.json`)).json())) texts.set(k, v);
  } catch { return; } // in English, but it works
  const fixed = (k) => k.replace(/\{\d\}/g, '').length;
  patterns = [...texts].filter(([k]) => /\{\d\}/.test(k)).sort(([a], [b]) => fixed(b) - fixed(a))
    .map(([k, v]) => [new RegExp('^' + k.split(/\{\d\}/).map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('([^]+?)') + '$'), v]);
  patterns.seen = new Map();
  document.documentElement.style.setProperty('--select-all', JSON.stringify(tr('Select everything')));
}
const languagePicker = () => h('select', { 'aria-label': 'Language', onchange: (e) => { localStorage.lang = e.target.value; location.reload(); } },
  Object.entries(LANGUAGES).map(([k, name]) => h('option', { value: k, selected: k === lang, lang: k }, raw(name))));
