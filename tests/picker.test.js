// The picker's species names, read off the book the launcher actually sends.
// A version the page does not recognise makes it treat the whole book as a flat name
// map, and every slot then reads "No. 679" instead of "Honedge", so the shape below is
// taken from wiki_compact (src/main.rs) rather than made up.
// Run: node tests/picker.test.js
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const html = fs.readFileSync(path.join(__dirname, '../assets/tracker/window.html'), 'utf8');
const script = html.slice(html.indexOf('<script>') + 8, html.lastIndexOf('</script>'));

// Just enough of a page for the picker's own script: it looks up fixed ids, listens, and
// writes cards into one list, so nothing here needs to render.
function el(tag) {
  return {
    tagName: String(tag || 'div').toUpperCase(),
    children: [],
    dataset: {},
    style: { setProperty() {}, removeProperty() {}, getPropertyValue: () => '' },
    innerHTML: '',
    textContent: '',
    className: '',
    id: '',
    hidden: false,
    type: '',
    value: '',
    checked: false,
    classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    addEventListener() {},
    removeEventListener() {},
    appendChild(child) { this.children.push(child); return child; },
    removeChild() {},
    setAttribute() {},
    getAttribute: () => null,
    hasAttribute: () => false,
    removeAttribute() {},
    querySelector: () => el('div'),
    querySelectorAll: () => [],
    closest: () => null,
    focus() {},
    blur() {},
  };
}

const made = [];
const byId = {};
global.document = {
  documentElement: el('html'),
  head: el('head'),
  body: el('body'),
  createElement(tag) { const node = el(tag); made.push(node); return node; },
  createElementNS: (ns, tag) => el(tag),
  createDocumentFragment: () => el('fragment'),
  getElementById(id) { byId[id] = byId[id] || el('div'); return byId[id]; },
  querySelector: () => el('div'),
  querySelectorAll: () => [],
  addEventListener() {},
};
global.window = {
  innerWidth: 1000,
  innerHeight: 700,
  addEventListener() {},
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  requestAnimationFrame: (fn) => { fn(); return 1; },
};
global.localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
global.matchMedia = global.window.matchMedia;
global.requestAnimationFrame = (fn) => { fn(); return 1; };

// The page talks to the launcher by logging "PO {...}", which is noise in a test.
console.log = () => {};

eval(script);

// Every field wiki_compact writes at v3.
const book = {
  v: 3,
  t: ['Normal', 'Ghost'],
  c: ['#a8a878', '#705898'],
  s: { 132: ['Ditto', [0]], 679: ['Honedge', [1]] },
  g: ['kanto-route-1'],
  l: { 'kanto-route-1': 'Kanto Route 1' },
  h: { 679: [0] },
  o: [],
};

// In play the book and the dex arrive in either order and the list redraws each time,
// so only the draw after both is checked.
window.__pkrWiki(book);
made.length = 0;
window.__pkrDex({ seen: [132, 679], caught: [] });

const cards = made.filter((node) => node.innerHTML.includes('class="nm"'));
const drawn = cards.map((node) => node.innerHTML).join('\n');

assert.equal(cards.length, 2, 'a card per seen species');
assert.match(drawn, />Honedge</, '679 is spelled, not "No. 679"');
assert.match(drawn, />Ditto</, '132 is spelled');
assert.doesNotMatch(drawn, /No\. 679|No\. 132/, 'no card falls back to a dex number');

process.stdout.write('picker names: the v3 book reads as spelled species\n');
