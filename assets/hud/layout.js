/* The HUD's own layout, and the menu flap's shelves.
 *
 * The skin in hud.css draws the pieces but does not move them: the page's HUD lives in one stack, and the
 * sheet is made for five corners. This gathers each corner's pieces into a layer of its own, so the corners
 * are real seats and every corner piece is scaled by one number (--pmp-k) taken from the window, which is
 * the screen-size scaling the skin is drawn at. 1440 is the width the sheet was measured at; narrower
 * windows scale down, never past the floor, so nothing collapses to nothing.
 *
 * The menu flap has no headings, so four section rows and a Menu title are put among its own keys, and CSS
 * paints them. The keys, their handlers and their words stay the game's.
 *
 * The game re-renders pieces (a catch note appears on the first catch, a window redraws the bar), so the
 * layers are repaired whenever the window changes size and the Menu's shelves are put back if it is rebuilt.
 * The only watcher is on the body's direct children, which is cheap; nothing here watches the whole page.
 *
 * All of it is the skin's: with the HUD off (pmp.hud '0') every piece goes back where the game had it, the
 * headings come out, and --pmp-k is cleared. Settings > Interface calls set(false) the moment it is turned off.
 */
(function () {
  if (window.__pmpLayout) return;
  var REF = 1440, FLOOR = 0.7;
  var HUD_KEY = 'pmp.hud';

  var on = true;
  try { on = localStorage.getItem(HUD_KEY) !== '0'; } catch (e) { /* storage blocked: this visit only */ }

  /* The world's own Menu bar is built by the game's menus only once a character is in the
     world (apps/web/src/menus.ts), so its presence is the honest "a world is up" test. The
     title screen is not: on a boot that never reaches a world there is no title either, and
     the skin would mount on a black page. */
  function inWorld() { return !!document.getElementById('menubar'); }

  var live = false;   /* what is painted: the skin is on AND there is a world to paint it over */

  /* corner, transform origin, z, and the pieces that belong in it */
  var spec = [
    ['bl', '0% 100%', 4, ['.hotbar', '#party']],
    ['bc', '50% 100%', 7, ['#btn-ball', '#tc-orders']],
    ['br', '100% 100%', 7, ['#tc']],
    ['mr', '100% 0%', 5, ['#minimap', '#tracker', '#target', '#catchnotes']],
    ['tl', '0% 0%', 20, ['#game-clock', '#where', '#hud-stack', '#netchat']]
  ];

  var layers = {};
  var homes = [];   /* where each moved piece came from, so off can put it back */
  var plate = null;

  /* An older copy of this script may already have built its layers on the page. Take every
   * piece back out of them first, the panel's children included, then drop the empty boxes:
   * two panels stacked would paint the same dark face twice and read as solid, not glass. */
  [].forEach.call(document.querySelectorAll('.pmp-layer'), function (old) {
    [].forEach.call(old.querySelectorAll('.pmp-bc-plate'), function (oldPlate) {
      while (oldPlate.firstChild) document.body.appendChild(oldPlate.firstChild);
      oldPlate.remove();
    });
    while (old.firstChild) document.body.appendChild(old.firstChild);
    old.remove();
  });
  [].forEach.call(document.querySelectorAll('body > .pmp-bc-plate'), function (stray) {
    while (stray.firstChild) document.body.appendChild(stray.firstChild);
    stray.remove();
  });

  spec.forEach(function (g) {
    var el = document.createElement('div');
    el.className = 'pmp-layer pmp-' + g[0];
    el.id = 'pmp-layer-' + g[0];
    el.style.setProperty('--pmp-o', g[1]);
    el.style.zIndex = String(g[2]);
    document.body.appendChild(el);
    layers[g[0]] = el;
    if (g[0] === 'bc') {
      plate = document.createElement('div');
      plate.className = 'pmp-bc-plate';
      el.appendChild(plate);
    }
  });

  function remember(node) {
    for (var i = 0; i < homes.length; i++) if (homes[i].node === node) return;
    homes.push({ node: node, parent: node.parentElement, next: node.nextSibling });
  }

  function inLayer(node) {
    var p = node && node.parentElement;
    /* the ball and the order keys sit inside the plate, which sits inside a layer: one step
       deeper, and they were missed, so turning the skin off left the ball stuck in the plate
       and it never came back to the rail (Aris, 2026-12-05: no ball on the action panel) */
    return !!(p && (p.classList.contains('pmp-layer') || p === plate));
  }

  /* gather every corner piece into its layer */
  function mount() {
    spec.forEach(function (g) {
      var target = g[0] === 'bc' ? plate : layers[g[0]];
      g[3].forEach(function (sel) {
        var node = document.querySelector(sel);
        if (!node || node.parentElement === target) return;
        if (!inLayer(node)) remember(node); /* a piece the game put back has a fresh home to keep */
        target.appendChild(node);
      });
    });
  }

  /* and hand every one of them back to the game */
  function unmount() {
    for (var i = 0; i < homes.length; i++) {
      var h = homes[i];
      if (!inLayer(h.node)) continue;
      if (h.next && h.next.parentElement === h.parent) h.parent.insertBefore(h.node, h.next);
      else if (h.parent) h.parent.appendChild(h.node);
    }
    homes.length = 0;
  }

  /* the room between the party and the deck decides where the action plate sits */
  function room() {
    if (!live) return;
    var p = document.querySelector('#party'), t = document.querySelector('#tc');
    if (!p || !t) return;
    var k = Math.max(FLOOR, Math.min(1, window.innerWidth / REF));
    var mid = window.innerWidth / 2, need = 186 * k;
    var pr = p.getBoundingClientRect(), tr = t.getBoundingClientRect();
    var ok = (mid - pr.right) >= need && (tr.left - mid) >= need;
    document.documentElement.classList.toggle('pmp-nopanel', !ok);
    var orders = document.querySelector('#tc-orders');
    var want = ok ? layers.bc : layers.br;
    if (orders && orders.parentElement !== want) {
      if (!inLayer(orders)) remember(orders);
      want.appendChild(orders);
    }
    var notes = document.querySelector('#catchnotes');
    if (notes && notes.parentElement !== layers.mr) {
      if (!inLayer(notes)) remember(notes);
      layers.mr.appendChild(notes);
    }
    if (orders) orders.style.removeProperty('--pmp-dx');
    if (!ok) alignPlate();
  }

  /* the game may put a piece back where it came from when it re-renders: put it home again */
  function repair() {
    if (!live) return;
    spec.forEach(function (g) {
      g[3].forEach(function (sel) {
        var node = document.querySelector(sel);
        if (sel === '#tc-orders' || !node) return;
        var target = g[0] === 'bc' ? plate : layers[g[0]];
        if (node.parentElement !== target) {
          if (!inLayer(node)) remember(node);
          target.appendChild(node);
        }
      });
    });
  }

  /* the action plate's left edge goes on the Capture Style chip's, whatever the deck measures */
  function alignPlate() {
    if (!live) return;
    /* with no room the panel does not grow and the keys are placed by the sheet against the
       deck's own edge; nudging them here as well doubled the offset and threw them off the
       right side of the screen (live: --pmp-dx 832px, keys at x 1495 in a 1270 window) */
    if (document.documentElement.classList.contains('pmp-nopanel')) {
      var loose = document.querySelector('#tc-orders');
      if (loose) loose.style.removeProperty('--pmp-dx');
      return;
    }
    var chip = document.querySelector('#tc .g-act');
    var ord = document.querySelector('#tc-orders');
    if (!chip || !ord) return;
    ord.style.setProperty('--pmp-dx', '0px');
    var k = Math.max(FLOOR, Math.min(1, window.innerWidth / REF));
    var d = (chip.getBoundingClientRect().left - ord.getBoundingClientRect().left) / k;
    ord.style.setProperty('--pmp-dx', d.toFixed(1) + 'px');
  }

  /* the target's card goes right under the log; nudge it a little at a time and stop when it is close */
  function seatTarget() {
    if (!live) return;
    var t = document.querySelector('#target'), tr = document.querySelector('#tracker');
    if (!t || !tr) return;
    var cs = getComputedStyle(t);
    if (cs.display === 'none' || cs.visibility === 'hidden' || !t.getBoundingClientRect().height) {
      t.style.removeProperty('--pmp-ty');
      return;
    }
    var k = Math.max(FLOOR, Math.min(1, window.innerWidth / REF));
    var want = tr.getBoundingClientRect().bottom + 7 * k;
    var have = t.getBoundingClientRect().top;
    if (Math.abs(want - have) < 1) return;
    var cur = parseFloat(t.style.getPropertyValue('--pmp-ty')) || 0;
    t.style.setProperty('--pmp-ty', (cur + (want - have) / k).toFixed(1) + 'px');
  }

  /* the menu flap's shelves: its own keys, gathered onto four named rows */
  function menuShelves() {
    var bar = document.querySelector('#menubar');
    if (!bar) return;
    if (!live) {
      var t = bar.querySelector('.pmp-menu-title'); if (t) t.remove();
      [].forEach.call(bar.querySelectorAll('.pmp-menu-sec'), function (s) { s.remove(); });
      return;
    }
    if (!bar.querySelector('.pmp-menu-title')) {
      var head = document.createElement('div');
      head.className = 'pmp-menu-title';
      head.textContent = 'Menu';
      bar.insertBefore(head, bar.firstElementChild);
    }
    [['trainer', 'Trainer', '[data-win="party"]'],
     ['world', 'World', '[data-win="map"]'],
     ['pack', 'Pack', '[data-win="bag"]'],
     ['system', 'System', '[data-settings]']].forEach(function (row) {
      if (bar.querySelector('[data-sec="' + row[0] + '"]')) return;
      var at = bar.querySelector(row[2]);
      if (!at) return;
      var sec = document.createElement('div');
      sec.className = 'pmp-menu-sec';
      sec.dataset.sec = row[0];
      sec.textContent = row[1];
      bar.insertBefore(sec, at);
    });
  }

  /* the hotbar is the health group's own shelf: its left edge on the first ring, the rings'
     width, held 8px above the trainer's bar. Measured every time, so it follows the group at
     any size. The party's own box is only the rings' row; the trainer's bar sits above it. */
  function seatHotbar() {
    if (!live) return;
    var hb = document.querySelector('.hotbar'), p = document.querySelector('#party');
    if (!hb || !p) return;
    var k = Math.max(FLOOR, Math.min(1, window.innerWidth / REF));
    var pr = p.getBoundingClientRect();
    if (!pr.width) return;
    var pad = parseFloat(getComputedStyle(p).paddingLeft) || 0; /* the trainer's seat, local px */
    var top = pr.top;
    var trainer = p.querySelector('.mon.trainer');
    if (trainer) {
      var tr = trainer.getBoundingClientRect();
      if (tr.width && tr.top < top) top = tr.top;
    }
    var left = pr.left / k + pad;
    var bottom = (window.innerHeight - top) / k + 8;
    var width = Math.max(200, pr.width / k - pad);
    /* the sheet's own values are the truth: the party is measured again on the tick below, and a
       piece the game rebuilt comes back with none, so only a real change is written */
    if (hb.style.getPropertyValue('--pmp-hb-left') === left.toFixed(1) + 'px' &&
        hb.style.getPropertyValue('--pmp-hb-bottom') === bottom.toFixed(1) + 'px' &&
        hb.style.getPropertyValue('--pmp-hb-w') === width.toFixed(1) + 'px') return;
    hb.style.setProperty('--pmp-hb-left', left.toFixed(1) + 'px');
    hb.style.setProperty('--pmp-hb-bottom', bottom.toFixed(1) + 'px');
    hb.style.setProperty('--pmp-hb-w', width.toFixed(1) + 'px');
  }

  /* the panel's key chip is drawn on the plate, so the plate carries the ball's own letter:
     a pseudo-element cannot read another element's attribute, and the game can rebind or clear
     the key at any time (main.ts paintRailKeys), so it is checked with the rest, every tick */
  function paintKey() {
    if (!live || !plate) return;
    var b = document.querySelector('#btn-ball');
    var k = (b && b.getAttribute('data-k')) || '';
    if (k ? plate.getAttribute('data-k') !== k : plate.hasAttribute('data-k')) {
      if (k) plate.setAttribute('data-k', k);
      else plate.removeAttribute('data-k');
    }
  }

  function setK() {
    var root = document.documentElement;
    if (!live) {
      root.style.removeProperty('--pmp-k');
      root.classList.remove('pmp-nopanel');
      return;
    }
    var k = Math.max(FLOOR, Math.min(1, window.innerWidth / REF));
    root.style.setProperty('--pmp-k', String(k));
    repair();
    room();
    seatTarget();
    seatHotbar();
    paintKey();
    alignPlate();
    menuShelves();
  }

  /* the whole skin's layout, on or off: called at boot and by Settings > Interface */
  function set(value) {
    on = !!value;
    sync();
  }

  /* paint only when the skin is on and a world is up. Off, or on the title screen, the page is
     entirely the game's: pieces go back, the scale comes off, the menu is the game's own. */
  function sync() {
    var want = on && inWorld();
    if (want === live) return;
    live = want;
    if (want) { mount(); setK(); return; }
    unmount();
    var root = document.documentElement;
    root.style.removeProperty('--pmp-k');
    root.classList.remove('pmp-nopanel');
    menuShelves();
  }

  /* a catch note and a rebuilt Menu arrive after the start: take them the moment they land */
  var watch = new MutationObserver(function (rows) {
    if (!live) return;
    var hit = rows.some(function (r) {
      return [].some.call(r.addedNodes, function (n) { return n.id === 'catchnotes'; });
    });
    if (hit) setK();
    if (rows.some(function (r) {
      return [].some.call(r.addedNodes, function (n) { return n.id === 'menubar' || (n.nodeType === 1 && n.closest && n.closest('#menubar')); });
    })) menuShelves();
  });
  watch.observe(document.body, { childList: true, subtree: false });

  /* the log grows as the quest says more and the deck changes width with the window: re-seat them */
  var ro = null;
  if (window.ResizeObserver) {
    ro = new ResizeObserver(function () { seatTarget(); seatHotbar(); alignPlate(); });
    ['#tracker', '#target', '#tc'].forEach(function (sel) {
      var el = document.querySelector(sel);
      if (el) ro.observe(el);
    });
  }

  sync();
  /* the world and the title swap by adding and removing #title, with no event to hear; one
     cheap look a second is enough, and the skin comes off the moment the title is back. The
     world also builds its HUD after the pick, so a piece that lands late is taken then, and the
     hotbar is re-seated: on entering the world the party is still being laid out, and a seat
     measured then leaves the shelf over the trainer's plate (Aris, 2026-12-05, a narrow window). */
  setInterval(function () { sync(); if (live) { repair(); seatHotbar(); paintKey(); } }, 900);
  window.addEventListener('resize', setK);

  window.__pmpLayout = {
    set: set,
    setK: setK,
    layers: layers
  };
})();
