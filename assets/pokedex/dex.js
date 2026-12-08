/* The Pokédex, mounted on the game's own page in place of the game's own dex window.
 *
 * The whole look is the launcher's; every word on it is the game's. Nothing is fetched: the
 * species, their types, stats, sizes, field notes, drops and research come from the game's own
 * story and its Pokédex (window.__wr.story, journal.ts DexView and dexhunt.ts Research), and the
 * only pictures are SpriteCollab portraits from the same pinned commit the game already loads.
 *
 * The game redraws its window every 300 ms (menus.ts), so this never sits inside it: #pkdx is a
 * page of its own, fixed over the screen, and the game's window is hidden by CSS while it is up.
 * When the window closes, this goes with it and the game's own screen comes back untouched.
 */
(function () {
  if (window.__pkdx) return;
  window.__pkdx = 1;

  var SC = 'https://cdn.jsdelivr.net/gh/PMDCollab/SpriteCollab@7df3fd29224c28cb1d54c056ef7c9fd295017d5d/portrait/';
  var LAST = 1025;
  var RANGES = [
    ['kanto', 'Kanto', 1, 151], ['johto', 'Johto', 152, 251], ['hoenn', 'Hoenn', 252, 386],
    ['sinnoh', 'Sinnoh', 387, 493], ['unova', 'Unova', 494, 649], ['kalos', 'Kalos', 650, 721],
    ['alola', 'Alola', 722, 809], ['galar', 'Galar', 810, 905], ['paldea', 'Paldea', 906, 1025],
    ['national', 'National', 1, 1025]
  ];
  var RANK = ['Common', 'Uncommon', 'Rare', 'Very rare'];

  var sprite = function (n) { return SC + String(n).padStart(4, '0') + '/Normal.png'; };

  var pad = function (n) { return String(n).padStart(4, '0'); };
  var esc = function (s) {
    return String(s == null ? '' : s).replace(/[&<>"]/g, function (c) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c];
    });
  };
  var cap = function (s) { s = String(s == null ? '' : s); return s ? s.charAt(0).toUpperCase() + s.slice(1) : ''; };
  var call = function (fn, fallback) { try { var v = fn(); return v == null ? fallback : v; } catch (e) { return fallback; } };

  function wr() { return window.__wr || null; }
  function story() { var g = wr(); return (g && g.story) || null; }
  function dexv() { var s = story(); return (s && s.dex) || null; }
  function host() { var d = dexv(); return (d && d.h) || null; }
  function prog() { var s = story(); return (s && s.progress) || null; }
  function hudOff() { try { return localStorage.getItem('pmp.hud') === '0'; } catch (e) { return false; } }

  function regionOf(n) {
    for (var i = 0; i < RANGES.length - 1; i++) if (n >= RANGES[i][2] && n <= RANGES[i][3]) return RANGES[i][1];
    return RANGES[0][1];
  }
  function idsOf(key) {
    var r = RANGES[RANGES.length - 1];
    for (var i = 0; i < RANGES.length; i++) if (RANGES[i][0] === key) r = RANGES[i];
    var out = [];
    for (var n = r[2]; n <= r[3]; n++) out.push(n);
    return out;
  }
  function statOf(d) {
    var p = prog(); if (!p) return 'none';
    if (p.caught && p.caught.has(d)) return 'caught';
    if (p.seen && p.seen.has(d)) return 'seen';
    return 'none';
  }
  function shinyOf(d) { var p = prog(); return !!(p && p.caught && p.caught.has(d) && call(function () { return p.shinyCaught(d); }, false)); }
  function lvlOf(d) { var h = host(); return h && h.research ? call(function () { return h.research.level(d); }, 0) : 0; }
  function nameOf(d) { var h = host(); return h ? call(function () { return h.name(d); }, '') : ''; }
  function typesOf(d) {
    var h = host();
    var t = h ? call(function () { return h.types(d) || []; }, []) : [];
    var out = [];
    for (var i = 0; i < t.length; i++) if (out.indexOf(t[i]) < 0) out.push(t[i]);
    return out;
  }
  function typeName(t) { var h = host(); return h ? call(function () { return h.typeName(t) || ''; }, '') : ''; }
  function typeColor(t) { var h = host(); return h ? call(function () { return h.typeColor(t) || '#8b9ab5'; }, '#8b9ab5') : '#8b9ab5'; }
  function chip(t) {
    var n = typeName(t) || '?';
    return '<span class="tchip" style="--tc:' + esc(typeColor(t)) + '">' + esc(n) + '</span>';
  }

  var ui = { region: 'national', q: '', type: -1, status: 'all', sort: 'num', pick: 0, form: 0, view: 'dir' };
  var rootEl = null, seenWindow = null, lastVer = -1;

  var SHELL = [
    '<div class="stage"><div class="frame">',
    '<div class="fill"></div>',
    '<div class="app">',
    '<section class="view" id="pkdx-dir">',
    '<header class="rail">',
    '<div class="title"><span class="dia"></span><b>Pok\u00e9dex</b></div>',
    '<nav class="tabs" id="pkdx-tabs"></nav>',
    '<label class="search"><svg viewBox="0 0 24 24"><circle cx="11" cy="11" r="7"/><path d="M20 20l-4.5-4.5"/></svg>',
    '<input id="pkdx-q" type="text" placeholder="Search species" autocomplete="off" spellcheck="false">',
    '<button class="clearq" data-clear="1" aria-label="Clear search" title="Clear" hidden>\u00d7</button></label>',
    '<button class="closex" data-close="1" aria-label="Close the Pok\u00e9dex" title="Close">',
    '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg></button>',
    '</header>',
    '<div class="filters">',
    '<div class="dexrow"><span class="lb">Caught</span><span class="num" id="pkdx-ncaught">0</span>',
    '<span class="bar8"><i id="pkdx-prog"></i></span><span class="nat" id="pkdx-nnat"></span></div>',
    '<div class="seg" id="pkdx-status">',
    '<button data-status="all" aria-pressed="true">All</button>',
    '<button data-status="caught" aria-pressed="false">Caught</button>',
    '<button data-status="seen" aria-pressed="false">Seen</button>',
    '<button data-status="none" aria-pressed="false">Missing</button>',
    '</div>',
    '<label class="field"><select id="pkdx-typef"></select></label>',
    '<label class="field"><select id="pkdx-sort">',
    '<option value="num">Number</option><option value="name">Name</option><option value="type">Type</option>',
    '</select></label>',
    '</div>',
    '<div class="scroller" id="pkdx-scroller"><div class="grid" id="pkdx-grid"></div></div>',
    '<footer class="rail foot"><span class="range" id="pkdx-range">\u2014</span>',
    '<span class="totals" id="pkdx-totals"></span>',
    '<span class="hint"><span class="k">CLICK</span> OPEN<span class="k">/</span>SEARCH<span class="k">\u2190\u2192</span>FLIP</span></footer>',
    '</section>',
    '<section class="view" id="pkdx-det" hidden>',
    '<header class="rail">',
    '<button class="back" data-back="1">\u25c0 INDEX</button>',
    '<div class="crumb"><span id="pkdx-crregion"></span><span>/</span><b id="pkdx-crname"></b></div>',
    '<div class="navp"><button data-step="-1" aria-label="Previous">\u25c0</button>',
    '<span class="pos" id="pkdx-pos"></span>',
    '<button data-step="1" aria-label="Next">\u25b6</button></div>',
    '<button class="closex" data-close="1" aria-label="Close the Pok\u00e9dex" title="Close">',
    '<svg viewBox="0 0 24 24"><path d="M6 6l12 12M18 6L6 18"/></svg></button>',
    '</header>',
    '<div class="body" id="pkdx-body"><div class="cols">',
    '<aside class="col" id="pkdx-left"></aside>',
    '<main class="core" id="pkdx-core"></main>',
    '<aside class="col" id="pkdx-right"></aside>',
    '</div></div>',
    '<div class="dock" id="pkdx-dock"></div>',
    '</section>',
    '</div></div></div>'
  ].join('');

  function $(sel) { return rootEl ? rootEl.querySelector(sel) : null; }

  function buildChrome() {
    var tabs = $('#pkdx-tabs');
    tabs.innerHTML = RANGES.map(function (r) {
      return '<button data-region="' + r[0] + '" aria-pressed="' + String(r[0] === ui.region) + '">' + esc(r[1]) + '</button>';
    }).join('');

    var sel = $('#pkdx-typef');
    var opts = ['<option value="-1">All types</option>'];
    for (var t = 0; t < 18; t++) {
      var nm = typeName(t);
      if (nm) opts.push('<option value="' + t + '">' + esc(nm) + '</option>');
    }
    sel.innerHTML = opts.join('');

    var clearq = rootEl.querySelector('.clearq');
    $('#pkdx-q').addEventListener('input', function () {
      ui.q = this.value;
      if (clearq) clearq.hidden = !this.value;
      renderGrid();
    });
    sel.addEventListener('change', function () {
      ui.type = Number(this.value);
      renderGrid();
    });
    $('#pkdx-sort').addEventListener('change', function () {
      ui.sort = this.value;
      renderGrid();
    });
  }

  /* ---------------- the list ---------------- */
  function filtered() {
    var list = idsOf(ui.region), q = ui.q.trim().toLowerCase().replace(/^#/, ''), num = /^\d+$/.test(q) ? q : '';
    var out = [];
    for (var i = 0; i < list.length; i++) {
      var d = list[i], st = statOf(d);
      if (num && String(d).indexOf(num) !== 0) continue;
      if (q && !num) {
        if (st === 'none') continue;
        if (nameOf(d).toLowerCase().indexOf(q) < 0) continue;
      }
      if (ui.type >= 0 && (st === 'none' || typesOf(d).indexOf(ui.type) < 0)) continue;
      if (ui.status !== 'all' && st !== ui.status) continue;
      out.push({ d: d, st: st });
    }
    if (ui.sort === 'name') {
      out.sort(function (a, b) {
        var an = a.st === 'none' ? '\uffff' : nameOf(a.d).toLowerCase(), bn = b.st === 'none' ? '\uffff' : nameOf(b.d).toLowerCase();
        return an < bn ? -1 : an > bn ? 1 : a.d - b.d;
      });
    } else if (ui.sort === 'type') {
      out.sort(function (a, b) {
        var at = a.st === 'none' ? 99 : (typesOf(a.d)[0] || 99), bt = b.st === 'none' ? 99 : (typesOf(b.d)[0] || 99);
        return at - bt || a.d - b.d;
      });
    }
    return out;
  }

  function tile(r) {
    var d = r.d, st = r.st, shiny = shinyOf(d), rl = lvlOf(d);
    var art = st === 'none'
      ? '<span class="none">?</span>'
      : '<img loading="lazy" decoding="async" alt="" src="' + sprite(d) + '">';
    var types = st === 'none' ? [] : typesOf(d);
    var marks = (shiny ? '<span class="star" title="Shiny">\u2605</span>' : '') + '<span class="pin"></span>';
    return '<button class="tile" data-d="' + d + '" data-st="' + st + '">' +
      '<div class="top"><span class="no">No. ' + pad(d) + '</span><span class="marks">' + marks + '</span></div>' +
      '<div class="art">' + art + '</div>' +
      '<div class="nm">' + (st === 'none' ? '\u2014' : esc(nameOf(d))) + '</div>' +
      '<div class="ty">' + types.map(chip).join('') + (rl > 1 ? '<span class="rl" title="Research level ' + rl + '">R' + rl + '</span>' : '') + '</div>' +
      '</button>';
  }

  function renderGrid() {
    var grid = $('#pkdx-grid'); if (!grid) return;
    var list = filtered(), frag = document.createDocumentFragment();
    if (!list.length) {
      var e = document.createElement('div');
      e.className = 'empty';
      e.textContent = 'NOTHING IN THE ARCHIVE MATCHES';
      frag.appendChild(e);
    } else {
      var html = [];
      for (var i = 0; i < list.length; i++) html.push(tile(list[i]));
      var box = document.createElement('div');
      box.innerHTML = html.join('');
      while (box.firstChild) frag.appendChild(box.firstChild);
    }
    grid.replaceChildren(frag);

    var caught = 0;
    for (var j = 0; j < list.length; j++) if (list[j].st === 'caught') caught++;
    $('#pkdx-ncaught').textContent = caught.toLocaleString();
    $('#pkdx-prog').style.width = (list.length ? (caught / list.length) * 100 : 0).toFixed(1) + '%';
    var total = list.length ? (list[0].d + '\u2013' + list[list.length - 1].d) : '';
    $('#pkdx-nnat').textContent = list.length.toLocaleString() + ' nat.';
    $('#pkdx-range').textContent = list.length
      ? list.length.toLocaleString() + ' ENTRIES \u00b7 ' + pad(list[0].d) + '\u2013' + pad(list[list.length - 1].d)
      : '0 ENTRIES';
    void total;
    var p = prog();
    $('#pkdx-totals').textContent = p ? ('SEEN ' + p.seen.size + ' \u00b7 CAUGHT ' + p.caught.size) : '';
  }

  /* ---------------- one species ---------------- */
  function panel(title, inner) {
    return '<div class="panel"><h5>' + title + '</h5>' + inner + '</div>';
  }
  function rows(list) {
    return '<dl style="margin:0">' + list.map(function (r) {
      return '<div class="row"><dt>' + esc(r[0]) + '</dt><dd class="' + (r[2] || '') + '">' + r[1] + '</dd></div>';
    }).join('') + '</dl>';
  }

  /* The game draws its sprites itself: ask it for this one, straight into the canvas it is shown in,
     so the game's own loop keeps it walking. The canvas fills the ring, and the inner disc's circle
     is the only edge it is cut at. */
  function drawSprite(box, tries) {
    if (!box) return;
    var c = box.querySelector('canvas[data-spr]');
    if (!c) return;
    var d = Number(c.getAttribute('data-spr'));
    if (!d) return;
    var h = host();
    if (!h) return;
    var drew = call(function () { return h.sprite(d, c.getContext('2d')); }, false);
    if (!drew && (tries === undefined ? 12 : tries) > 0) {
      var r = tries === undefined ? 11 : tries - 1;
      setTimeout(function () { if (c.isConnected) drawSprite(box, r); }, 400);
    }
  }

  /* a column shows what fits and pages the rest, so the page itself never scrolls */
  function applyPage(col, key) {
    var pages = ui[key + 'gs'] || [];
    var page = pages[ui[key]] || [];
    var kids = col.children;
    for (var i = 0; i < kids.length; i++) {
      if (kids[i].classList.contains('pager')) continue;
      kids[i].hidden = page.indexOf(i) < 0;
    }
    var count = col.querySelector('.pager span');
    if (count) count.textContent = (ui[key] + 1) + ' / ' + pages.length;
  }

  function paginateCol(col, key) {
    if (!col) return;
    var old = col.querySelector('.pager');
    if (old && old.parentNode) old.parentNode.removeChild(old);
    var kids = [].slice.call(col.children);
    for (var i = 0; i < kids.length; i++) { kids[i].hidden = false; kids[i].style.maxHeight = ''; kids[i].style.overflowY = ''; }
    if (!kids.length) { ui[key + 'gs'] = []; return; }

    var gap = 9, pagerH = 34;
    var full = Math.max(120, col.clientHeight);
    var pack = function (avail) {
      var out = [[]], used = 0;
      for (var j = 0; j < kids.length; j++) {
        var h = kids[j].offsetHeight;
        if (used && used + gap + h > avail) { out.push([]); used = 0; }
        out[out.length - 1].push(j);
        used += (used ? gap : 0) + h;
      }
      return out;
    };
    /* try the whole height first, and only pay for a pager when one is really needed */
    var pages = pack(full);
    var avail = full;
    if (pages.length > 1) { avail = Math.max(120, full - pagerH); pages = pack(avail); }
    ui[key + 'gs'] = pages;
    if (!(ui[key] >= 0) || ui[key] >= pages.length) ui[key] = 0;

    /* one section alone can be taller than the frame; it scrolls inside itself, the page does not */
    for (var pg = 0; pg < pages.length; pg++) {
      if (pages[pg].length !== 1) continue;
      var one = kids[pages[pg][0]];
      if (one.offsetHeight > avail) { one.style.maxHeight = avail + 'px'; one.style.overflowY = 'auto'; }
    }

    if (pages.length > 1) {
      var pager = document.createElement('div');
      pager.className = 'pager';
      pager.innerHTML = '<button data-page="' + key + ':-1" aria-label="Previous page">\u25c0</button>' +
        '<span>' + (ui[key] + 1) + ' / ' + pages.length + '</span>' +
        '<button data-page="' + key + ':+1" aria-label="Next page">\u25b6</button>';
      col.appendChild(pager);
    }
    applyPage(col, key);
  }

  function renderDetail() {
    var d = ui.pick, h = host(), p = prog();
    if (!d || !h || !p) { showDir(); return; }
    var st = statOf(d), seen = st !== 'none', caught = st === 'caught';
    var forms = seen ? call(function () { return h.forms ? (h.forms(d) || []) : []; }, []) : [];
    var form = 0;
    for (var i = 0; i < forms.length; i++) if (forms[i].dex === ui.form) form = ui.form;
    var s = form || d;

    var name = seen ? nameOf(s) : '?????';
    var types = seen ? typesOf(s) : [];
    var text = seen ? call(function () { return h.text(s); }, null) : null;
    var eco = seen ? call(function () { return h.eco(s); }, null) : null;
    var size = caught ? call(function () { return h.size(s); }, null) : null;
    var stats = caught ? call(function () { return h.stats(s); }, null) : null;
    var abil = caught ? call(function () { return h.abilities ? (h.abilities(s) || []) : []; }, []) : [];
    var groups = caught ? call(function () { return h.eggGroups ? (h.eggGroups(s) || []) : []; }, []) : [];
    var drop = call(function () { return h.drops ? (h.drops(d) || []) : []; }, []);
    var art = call(function () { return h.artists ? h.artists(s) : null; }, null);
    var lost = call(function () { return h.lost ? !!h.lost(d) : false; }, false);
    var rl = lvlOf(d), shiny = caught && shinyOf(d);

    $('#pkdx-crregion').textContent = regionOf(d);
    $('#pkdx-crname').textContent = name;
    $('#pkdx-pos').textContent = pad(d) + ' / ' + LAST;
    var prev = $('[data-step="-1"]'), next = $('[data-step="1"]');
    if (prev) prev.disabled = d <= 1;
    if (next) next.disabled = d >= LAST;

    /* ---- left: what the game knows of it ---- */
    var facts = [];
    var tally = call(function () { return p.research ? p.research.get(d) : null; }, null);
    if (tally && (tally.d || tally.c)) facts.push(['Beaten \u00b7 caught', tally.d.toLocaleString() + ' \u00b7 ' + tally.c.toLocaleString(), 'mono']);
    if (caught && size) {
      facts.push(['Height', (size[0] / 10).toFixed(1) + ' m', 'mono']);
      facts.push(['Weight', (size[1] / 10).toFixed(1) + ' kg', 'mono']);
    }
    if (caught && groups.length) facts.push(['Egg groups', esc(groups.join(', ')), 'cap']);
    if (caught && eco) {
      if (eco.habitat && eco.habitat.length) facts.push(['Habitat', esc(eco.habitat.map(cap).join(', ')), 'cap']);
      if (eco.active) facts.push(['Active', esc(eco.active === 'day' ? 'by day' : eco.active === 'night' ? 'at night' : eco.active === 'dusk' ? 'at dusk' : 'at any hour'), 'cap']);
      if (eco.diet) facts.push(['Diet', esc(cap(eco.diet)), 'cap']);
      if (eco.social) facts.push(['Lives', esc(cap(eco.social)), 'cap']);
    }
    if (!facts.length) facts.push(['Record', seen ? 'no field data yet' : 'not seen yet', '']);

    var left = panel('Field record', rows(facts));
    left += panel('Abilities', abil.length
      ? '<div class="abil">' + abil.map(function (a, i) {
        return '<span class="' + (abil.length > 2 && i === abil.length - 1 ? 'hid' : '') + '">' + esc(String(a).replace(/-/g, ' ')) + '</span>';
      }).join('') + '</div>'
      : '<div class="abil"><span class="none">' + (caught ? 'none recorded' : 'catch one to learn') + '</span></div>');
    left += panel('Introduced', rows([
      ['Region', esc(regionOf(d)), ''],
      ['National', pad(d), 'mono']
    ]));
    if (caught && eco && eco.rest) {
      left += panel('Field note', '<p class="noteline" style="border:0;padding:0;margin:0">' + esc(cap(eco.rest)) + '</p>');
    }
    if (lost) left += '<p class="lostnote">Not found anywhere yet: it cannot be met, caught or evolved into for now.</p>';

    /* ---- middle: the scanner ---- */
    /* the mon's own sprite, drawn by the game itself: the portrait we used before carried its own
       coloured backdrop and turned to mush when blown up to the ring */
    var portrait = seen
      ? '<canvas class="spr' + (st === 'seen' ? ' dim' : '') + '" width="96" height="96" data-spr="' + s + '"></canvas>'
      : '<span class="gone">???</span>';
    var rlBadge = rl > 0 ? '<span class="rlv" title="Research level ' + rl + '">' + rl + '</span>' : '';
    var stateWord = caught ? 'CAUGHT' : seen ? 'SEEN ONLY' : 'NO RECORD';
    var stateCls = caught ? '' : seen ? ' seen' : ' none';
    var entry = caught && text && text.entry
      ? '<p>' + esc(text.entry) + '</p>'
      : '<p>' + (seen ? 'Catch one to fill in its page.' : 'Not seen yet.') + '</p>';
    var formsHtml = forms.length
      ? '<div class="forms">' + [{ dex: 0, name: nameOf(d), types: typesOf(d), how: 'Its usual form.' }].concat(forms).map(function (f) {
        var on = (f.dex || 0) === form;
        return '<button data-form="' + (f.dex || 0) + '" class="' + (on ? 'on' : '') + '" aria-pressed="' + on + '"><b>' + esc(f.name) + '</b><small>' + esc(f.how || '') + '</small></button>';
      }).join('') + '</div>'
      : '';

    var core =
      '<div class="scan">' +
      '<div class="no">No. ' + pad(d) + '</div>' +
      '<div class="ring"><span class="track"></span><span class="spark"></span><span class="spark2"></span><div class="disc">' + portrait + '</div>' + rlBadge + '</div>' +
      '<div class="nm">' + esc(name) + (shiny ? ' <span class="star" style="color:var(--gold)">\u2605</span>' : '') + '</div>' +
      '<div class="genus">' + esc((text && text.category) || (seen ? 'unclassified' : 'unrecorded')) + '</div>' +
      '<div class="ty">' + types.map(chip).join('') + '</div>' +
      '<div class="state' + stateCls + '"><i></i>' + stateWord + '</div>' +
      '<div class="note"><b>POK\u00c9DEX ENTRY</b>' + entry + '</div>' +
      formsHtml +
      '</div>';

    /* ---- right: stats and what it drops ---- */
    var right = '';
    if (caught && stats) {
      var labels = [['HP', 0], ['Attack', 1], ['Defense', 2], ['Sp. Atk', 4], ['Sp. Def', 5], ['Speed', 3]];
      var total = 0;
      var statRows = labels.map(function (l) {
        var v = Number(stats[l[1]]) || 0; total += v;
        return '<div class="stat"><span class="nm">' + l[0] + '</span><span class="bar"><i style="--v:' + Math.min(100, v / 255 * 100).toFixed(0) + '%"></i></span><span class="v">' + v + '</span></div>';
      }).join('');
      right += panel('Base stats', statRows + '<div class="stat tot"><span class="nm">Total</span><span class="bar"></span><span class="v">' + total + '</span></div>');
    } else {
      right += panel('Base stats', '<p class="noteline" style="border:0;padding:0;margin:0">' + (caught ? 'no record' : 'catch one to learn') + '</p>');
    }
    if (drop.length) {
      right += panel('Drops', '<ul class="drops">' + drop.map(function (x) {
        return '<li class="r' + (x.rank || 0) + '"><b>' + esc(x.name) + '</b><span>' + esc(RANK[x.rank] || RANK[0]) + ' \u00b7 1 in ' + Number(x.odds).toLocaleString() + '</span>' + (x.have ? '<i title="You have it">\u2713</i>' : '') + '</li>';
      }).join('') + '</ul><p class="hint" style="margin:7px 0 0;font:400 9.5px/1.5 var(--body);color:var(--faint)">Each is rolled whenever you beat one, knocked out or caught. Strong ones drop twice as often.</p>');
    }
    var credit = art && art.length
      ? '<p class="credit">Sprite: ' + esc(art.join(', ')) + ' (SpriteCollab, CC BY-NC 4.0)</p>'
      : '<p class="credit">Sprite: SpriteCollab, CC BY-NC 4.0</p>';

    /* ---- the game's research, the tracker and the field log: these are panels like the
       rest, so they go into the two side columns and every column pages by itself ---- */
    var secs = [];
    if (seen && h.research && h.research.section) {
      var rhtml = call(function () { return h.research.section(d, form); }, '');
      if (rhtml) {
        var rbox = document.createElement('div');
        rbox.innerHTML = rhtml;
        secs = [].slice.call(rbox.querySelectorAll('.dx-sec'));
        if (!secs.length) secs = [].slice.call(rbox.children);
      }
    }

    /* the game shows only its number and not seen yet until it is met, so nothing about it
       leaks here either: no drops, no credit, no field data. */
    var cols = rootEl.querySelector('.cols');
    if (!seen) {
      left = ''; right = ''; secs = []; credit = '';
      if (cols) cols.classList.add('bare');
      if (lost) {
        var cut = core.lastIndexOf('</div>');
        core = core.slice(0, cut) + '<p class="lostnote" style="margin-top:8px">Not found anywhere yet: it cannot be met, caught or evolved into for now.</p>' + core.slice(cut);
      }
    } else if (cols) cols.classList.remove('bare');

    var leftEl = $('#pkdx-left'), rightEl = $('#pkdx-right');
    leftEl.innerHTML = left;
    rightEl.innerHTML = right;
    $('#pkdx-core').innerHTML = core;
    drawSprite($('#pkdx-core'));
    /* odd sections left, even right, so both sides carry their share */
    for (var si = 0; si < secs.length; si++) {
      (si % 2 === 0 ? leftEl : rightEl).appendChild(secs[si]);
    }
    /* the sprite credit closes the right column, so it never splits two panels */
    if (credit) rightEl.insertAdjacentHTML('beforeend', credit);
    if (seen) { paginateCol(leftEl, 'lp'); paginateCol(rightEl, 'rp'); }

    var near = [];
    for (var k = -2; k <= 2; k++) { var nd = d + k; if (nd >= 1 && nd <= LAST) near.push(nd); }
    $('#pkdx-dock').innerHTML = '<span class="lbl">NEARBY</span>' + near.map(function (n) {
      var ns = statOf(n);
      var img = ns === 'none' ? '<span class="miss">?</span>' : '<img loading="lazy" src="' + sprite(n) + '" alt="">';
      return '<button class="slot" data-d="' + n + '"' + (n === d ? ' aria-current="true"' : '') + '>' + img +
        '<span class="t"><b>' + (ns === 'none' ? '\u2014' : esc(nameOf(n))) + '</b><i>No. ' + pad(n) + '</i></span></button>';
    }).join('');
  }

  /* ---------------- mount, move, come down ---------------- */
  function showDir() {
    ui.view = 'dir'; ui.pick = 0;
    var dv = dexv(); if (dv) dv.pick = 0;
    var dir = $('#pkdx-dir'), det = $('#pkdx-det');
    if (dir) dir.hidden = false;
    if (det) det.hidden = true;
    renderGrid();
  }
  function openSpecies(d) {
    ui.view = 'det'; ui.pick = d; ui.form = 0; ui.lp = 0; ui.rp = 0;
    var dv = dexv(); if (dv) { dv.pick = d; dv.form = 0; }
    var dir = $('#pkdx-dir'), det = $('#pkdx-det');
    if (dir) dir.hidden = true;
    if (det) det.hidden = false;
    renderDetail();
    var body = $('#pkdx-body'); if (body) body.scrollTop = 0;
  }

  function onClick(e) {
    var t = e.target;
    if (!(t instanceof Element)) return;
    var b = t.closest('[data-hunt],[data-form],[data-step],[data-back],[data-region],[data-status],[data-d],[data-page],[data-clear],[data-close]');
    if (!b) return;

    /* the little x in the search box: empty it and put the cursor back, so typing starts over */
    if (b.hasAttribute('data-clear')) {
      var q = $('#pkdx-q');
      if (q) { q.value = ''; b.hidden = true; q.focus(); }
      ui.q = ''; renderGrid();
      return;
    }

    /* the window's close: the game owns the dex, so we ask it to close the way its own x does
       (menus.ts click on [data-close] -> close()). Only hiding the element left the game thinking
       the window was still open, so the dex never actually shut. */
    if (b.hasAttribute('data-close')) {
      var win = document.querySelector('body > .window[data-win="dex"]');
      var shut = win ? win.querySelector('[data-close]') : null;
      if (shut) shut.click();
      else {
        var hh = host();
        var closed = hh && hh.menus && typeof hh.menus.close === 'function'
          ? call(function () { hh.menus.close(); return true; }, false) : false;
        if (!closed && win) win.hidden = true;
      }
      unmount();
      return;
    }

    if (b.hasAttribute('data-page')) {
      var spec = b.getAttribute('data-page').split(':');
      var key = spec[0], delta = Number(spec[1]) || 0;
      var col = key === 'lp' ? $('#pkdx-left') : $('#pkdx-right');
      var pages = ui[key + 'gs'] || [];
      var next = ui[key] + delta;
      if (col && next >= 0 && next < pages.length) {
        ui[key] = next;
        applyPage(col, key);
      }
      return;
    }

    if (b.hasAttribute('data-hunt')) {
      var h = host();
      if (h && h.research && h.research.click) {
        var body = $('#pkdx-body'), top = body ? body.scrollTop : 0;
        if (h.research.click(b)) { renderDetail(); var nb = $('#pkdx-body'); if (nb) nb.scrollTop = top; }
      }
      return;
    }
    if (b.hasAttribute('data-form')) { ui.form = Number(b.getAttribute('data-form')); renderDetail(); return; }
    if (b.hasAttribute('data-step')) {
      var d = ui.pick + Number(b.getAttribute('data-step'));
      if (d >= 1 && d <= LAST) openSpecies(d);
      return;
    }
    if (b.hasAttribute('data-back')) { showDir(); return; }
    if (b.hasAttribute('data-region')) {
      ui.region = b.getAttribute('data-region');
      var dv = dexv(); if (dv) dv.range = ui.region;
      var tabs = b.parentNode;
      if (tabs) for (var i = 0; i < tabs.children.length; i++) tabs.children[i].setAttribute('aria-pressed', String(tabs.children[i] === b));
      var sc = $('#pkdx-scroller'); if (sc) sc.scrollTop = 0;
      renderGrid();
      return;
    }
    if (b.hasAttribute('data-status')) {
      ui.status = b.getAttribute('data-status');
      var seg = b.parentNode;
      if (seg) for (var j = 0; j < seg.children.length; j++) seg.children[j].setAttribute('aria-pressed', String(seg.children[j] === b));
      var s2 = $('#pkdx-scroller'); if (s2) s2.scrollTop = 0;
      renderGrid();
      return;
    }
    if (b.hasAttribute('data-d')) { openSpecies(Number(b.getAttribute('data-d'))); }
  }

  /* the game cancels wheel on the document, so our own page scrolls by hand */
  function onWheel(e) {
    var t = e.target;
    if (!(t instanceof Element)) return;
    var log = t.closest('.dx-log');
    if (log && log.scrollHeight > log.clientHeight) {
      var down = e.deltaY > 0;
      var can = down ? log.scrollTop + log.clientHeight < log.scrollHeight - 1 : log.scrollTop > 0;
      if (can) {
        log.scrollTop = Math.max(0, Math.min(log.scrollHeight - log.clientHeight, log.scrollTop + e.deltaY));
        e.preventDefault(); return;
      }
    }
    var sc = t.closest('#pkdx-body, #pkdx-scroller');
    if (!sc || sc.scrollHeight <= sc.clientHeight) return;
    sc.scrollTop = Math.max(0, Math.min(sc.scrollHeight - sc.clientHeight, sc.scrollTop + e.deltaY));
    e.preventDefault();
  }

  function onKey(e) {
    if (!rootEl) return;
    var t = e.target;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'SELECT' || t.tagName === 'TEXTAREA')) {
      if (e.key === 'Escape') t.blur();
      return;
    }
    if (e.key === 'PageDown' || e.key === 'PageUp') {
      var sc = ui.view === 'det' ? $('#pkdx-body') : $('#pkdx-scroller');
      if (sc && sc.scrollHeight > sc.clientHeight) {
        sc.scrollTop += (e.key === 'PageDown' ? 1 : -1) * Math.round(sc.clientHeight * 0.85);
        e.preventDefault(); e.stopPropagation();
      }
      return;
    }
    if (ui.view !== 'det') return;
    if (e.key === 'Escape' || e.key === 'Backspace') {
      e.preventDefault(); e.stopPropagation(); showDir();
    } else if (e.key === 'ArrowLeft' && ui.pick > 1) {
      e.preventDefault(); e.stopPropagation(); openSpecies(ui.pick - 1);
    } else if (e.key === 'ArrowRight' && ui.pick < LAST) {
      e.preventDefault(); e.stopPropagation(); openSpecies(ui.pick + 1);
    }
  }

  function imgErr(e) {
    var t = e.target;
    if (!(t instanceof HTMLImageElement) || !rootEl || !rootEl.contains(t)) return;
    var span = document.createElement('span');
    span.className = t.closest('.slot') ? 'miss' : 'none';
    span.textContent = '?';
    if (t.parentNode) t.parentNode.replaceChild(span, t);
  }

  function mount() {
    if (rootEl) return;
    /* a copy left behind by an earlier mount would sit on top of this one and show stale pages */
    var old = document.querySelectorAll('#pkdx');
    for (var oi = 0; oi < old.length; oi++) old[oi].remove();
    rootEl = document.createElement('div');
    rootEl.id = 'pkdx';
    rootEl.innerHTML = SHELL;
    document.body.appendChild(rootEl);

    var dv = dexv();
    ui.region = (dv && dv.range) || 'national';
    ui.pick = 0; ui.form = 0; ui.view = 'dir'; ui.q = ''; ui.status = 'all'; ui.type = -1; ui.sort = 'num';
    ui.lp = 0; ui.rp = 0; ui.lpgs = []; ui.rpgs = [];

    buildChrome();
    rootEl.addEventListener('click', onClick);
    rootEl.addEventListener('wheel', onWheel, { passive: false });
    rootEl.addEventListener('error', imgErr, true);
    document.addEventListener('keydown', onKey, true);
    document.documentElement.classList.add('pkdx-on');

    if (dv && dv.pick) openSpecies(dv.pick); else showDir();
    lastVer = prog() ? prog().version : -1;
  }

  function unmount() {
    if (!rootEl) return;
    document.removeEventListener('keydown', onKey, true);
    rootEl.remove();
    rootEl = null;
    document.documentElement.classList.remove('pkdx-on');
  }

  function refreshFromGame() {
    if (!rootEl) return;
    var p = prog(); if (!p) return;
    if (p.version === lastVer) return;
    lastVer = p.version;
    if (ui.view === 'det' && ui.pick) {
      var body = $('#pkdx-body'), top = body ? body.scrollTop : 0;
      renderDetail();
      var nb = $('#pkdx-body'); if (nb) nb.scrollTop = top;
    } else if (ui.view === 'dir') {
      var sc = $('#pkdx-scroller'), st = sc ? sc.scrollTop : 0;
      renderGrid();
      var ns = $('#pkdx-scroller'); if (ns) ns.scrollTop = st;
    }
  }

  function check() {
    var m = document.querySelector('body > .window[data-win="dex"]');
    var open = !hudOff() && !!(m && !m.hidden && !m.classList.contains('closing'));
    if (open && !rootEl) mount();
    else if (!open && rootEl) unmount();
    else if (open) refreshFromGame();
  }

  setInterval(check, 100);

  /* the window changed size, so what fits per column changed with it */
  var relayout = null;
  window.addEventListener('resize', function () {
    clearTimeout(relayout);
    relayout = setTimeout(function () {
      if (!rootEl || ui.view !== 'det') return;
      paginateCol($('#pkdx-left'), 'lp');
      paginateCol($('#pkdx-right'), 'rp');
    }, 140);
  });
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', check);
  else check();
})();
