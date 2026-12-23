'use strict';
// Shows the page in the reader's language. The English text is the key in i18n/<language>.json, so
// anything without a translation stays in English. In a sentence with inline elements, <1>…</1> and
// <2/> stand for those elements in order. Run desktop/test/translations.mjs after changing any text.
const packLanguages = ['ar', 'bs', 'ca', 'cs', 'de', 'el', 'es', 'et', 'fi', 'fr', 'ga', 'gl', 'he', 'hr', 'hu', 'id', 'it', 'ja',
  'ko', 'lt', 'lv', 'nb', 'nl', 'pa', 'pl', 'pt', 'pt-BR', 'ro', 'ru', 'sr', 'sv', 'ta', 'tr', 'ug', 'uk', 'vi', 'zh-Hans'];
const languageAliases = { iw: 'he', in: 'id', no: 'nb', nn: 'nb', 'zh-CN': 'zh-Hans', 'zh-SG': 'zh-Hans', zh: 'zh-Hans' };
// Elements whose content is not prose: commands, codes and form fields.
const opaqueTags = new Set(['CODE', 'KBD', 'PRE', 'SVG', 'TEXTAREA', 'SELECT', 'INPUT', 'SCRIPT', 'TEMPLATE']);
let packLanguage = 'en';
let packTranslations = {};

function pickLanguage(wanted) {
  for (const tag of wanted) {
    const parts = tag.split('-');
    if (parts[0] === 'en') return null;
    if (/^zh-(Hant|TW|HK|MO)/i.test(tag)) continue;
    for (let end = parts.length; end > 0; end--) {
      const name = parts.slice(0, end).join('-');
      const found = languageAliases[name] || name;
      if (packLanguages.includes(found)) return found;
    }
  }
  return null;
}

function t(text, values = {}) {
  return (packTranslations[text] || text).replace(/\{(\w+)\}/g, (whole, name) =>
    Object.hasOwn(values, name) ? values[name] : whole);
}
function secondsAgo(seconds) {
  return new Intl.RelativeTimeFormat(packLanguage, { numeric: 'always' }).format(-Math.max(0, Math.floor(seconds)), 'second');
}

const isProse = (node) => node.nodeType === 3 ? /\p{L}/u.test(node.data)
  : node.nodeType === 1 && !opaqueTags.has(node.tagName.toUpperCase()) && [...node.childNodes].some(isProse);

/** The sentence inside an element and the inline elements it numbers, or null if it has no text of its own. */
function messageOf(element) {
  const nodes = [...element.childNodes];
  if (!nodes.some((node) => node.nodeType === 3 && isProse(node))) return null;
  // Form fields before and after the text stay where they are. Values such as times can move.
  const belongs = (node) => isProse(node) || (node.nodeType === 3 ? /\S/.test(node.data) : ['SPAN', 'CODE'].includes(node.tagName?.toUpperCase()) && !node.getAttribute('aria-hidden'));
  const range = nodes.slice(nodes.findIndex(belongs), nodes.findLastIndex(belongs) + 1);
  const inline = [];
  const write = (node) => {
    if (node.nodeType === 3) return node.data;
    if (node.nodeType !== 1) return '';
    const number = inline.push(node);
    return isProse(node) ? `<${number}>${[...node.childNodes].map(write).join('')}</${number}>` : `<${number}/>`;
  };
  return { text: range.map(write).join('').replace(/\s+/g, ' ').trim(), range, inline };
}

/** Puts a translated sentence back around the same elements. Never reads the translation as HTML. */
function placeMessage({ range, inline }, translated) {
  const root = { children: [] };
  const open = [root];
  const used = new Set();
  for (const [part, single, start, end] of translated.matchAll(/<(\d+)\/>|<(\d+)>|<\/(\d+)>|[^<]+|</g)) {
    if (end) {
      if (open.length < 2 || open.pop().number !== end) return;
      continue;
    }
    const number = single || start;
    if (!number) { open.at(-1).children.push(part); continue; }
    if (!inline[number - 1] || used.has(number)) return;
    used.add(number);
    const item = { number, element: inline[number - 1], children: single ? null : [] };
    open.at(-1).children.push(item);
    if (start) open.push(item);
  }
  if (open.length > 1 || used.size !== inline.length) return;
  const build = (item) => typeof item === 'string' ? item : (item.children && item.element.replaceChildren(...item.children.map(build)), item.element);
  const lead = range[0].nodeType === 3 ? range[0].data.match(/^\s*/)[0] : '';
  const tail = range.at(-1).nodeType === 3 ? range.at(-1).data.match(/\s*$/)[0] : '';
  const marker = document.createTextNode('');
  range[0].before(marker);
  for (const node of range) node.remove();
  marker.replaceWith(lead, ...root.children.map(build), tail);
}

/** Calls found(text, replace) for each sentence and label under an element. */
function eachMessage(root, found) {
  for (const element of root.children) {
    eachLabel(element, found);
    eachSentence(element, found);
  }
}
function eachLabel(element, found) {
  const label = element.getAttribute('aria-label');
  if (label) found(label, (text) => element.setAttribute('aria-label', text));
  for (const child of (element.content || element).children) eachLabel(child, found);
}
function eachSentence(element, found) {
  if (element.content) { for (const child of element.content.children) eachSentence(child, found); return; }
  if (opaqueTags.has(element.tagName.toUpperCase())) return;
  const message = messageOf(element);
  if (message) found(message.text, (text) => placeMessage(message, text));
  else for (const child of [...element.children]) eachSentence(child, found);
}

async function startPack() {
  const language = pickLanguage(navigator.languages);
  if (language) {
    try {
      const response = await fetch(`i18n/${language}.json`);
      if (response.ok) {
        packTranslations = await response.json();
        packLanguage = language;
        document.documentElement.lang = language;
        document.documentElement.dir = ['ar', 'he', 'ug'].includes(language) ? 'rtl' : 'ltr';
        eachMessage(document.body, (text, replace) => { if (packTranslations[text]) replace(packTranslations[text]); });
      }
    } catch {} // English is already on the page.
  }
  const app = document.createElement('script');
  app.src = 'app.js';
  document.body.append(app);
}
if (typeof document !== 'undefined') startPack();
