/* The launcher's switch inside the game's Settings > Interface.
 *
 * Our HUD is the slate skin every rule in hud.css hangs under (html.pmphud), so turning it off is taking
 * that class off: the game's own look comes back untouched. The switch lives in localStorage under pmp.hud.
 *
 * The game's UI scale is the player's. It used to be pinned to 100% with its slider disabled while the skin
 * was on, on the belief that the sheet only holds at that size; that left a player on a large screen with a
 * small HUD and no way out but turning the skin off. The game zooms the pieces themselves (--ui-k) and the
 * corner layers take the same zoom, so the setting is left alone now, on and off.
 *
 * Device and Finish are the casing and palette the skin replaces, so they are hidden while the HUD is on
 * and one Work in progress card stands where they were.
 *
 * Nothing here watches the page. An observer on the whole document cost the game its frame: it woke on the
 * thousands of nodes the map and HUD touch every frame, so it is gone. Instead the Interface body is patched
 * when the panel opens, when anything in it is clicked or changed, and on a slow timer that only runs while
 * the panel is actually showing. There is no path by which our own writes can wake us.
 */
(function () {
  var HUD_KEY = 'pmp.hud';
  var on = true;
  try { on = localStorage.getItem(HUD_KEY) !== '0'; } catch (e) { /* storage blocked: this visit only */ }

  function keep(k, v) { try { localStorage.setItem(k, v); } catch (e) { /* this visit only */ } }

  function panel() { return document.getElementById('settings'); }
  function panelBody() {
    var p = panel();
    return p ? p.querySelector('.window > .body') : null;
  }
  function showing() {
    var p = panel();
    return !!p && !p.hidden;
  }

  /* The game's UI scale slider is left exactly as the game draws it. Nothing here writes its value or its
     disabled state: a player who raises it wants a bigger HUD, and the game's own zoom covers the skin. */

  /* Device and Finish are hidden while the skin is on, since it draws their casing itself; the card
     stands in their place. With the skin off they are the game's own again, so they come back. */
  function syncReplaced() {
    var body = panelBody();
    if (!body) return;
    var rows = [body.querySelector('[data-row="device"]'), body.querySelector('[data-row="deviceFinish"]')];
    for (var i = 0; i < rows.length; i++) {
      var row = rows[i];
      if (!row) continue;
      var want = on ? 'none' : '';
      if (row.style.display !== want) row.style.display = want;
    }
    var wip = body.querySelector('[data-row="hud-wip"]');
    if (wip) {
      var wantWip = on ? '' : 'none';
      if (wip.style.display !== wantWip) wip.style.display = wantWip;
    }
  }

  function apply() {
    var root = document.documentElement;
    if (root.classList.contains('pmphud') !== on) root.classList.toggle('pmphud', on);
    /* the layout is the skin's too: it gathers the panels and sets the scale, and puts them back when off */
    if (window.__pmpLayout && typeof window.__pmpLayout.set === 'function') window.__pmpLayout.set(on);
    syncReplaced();
    var sw = document.getElementById('set-hud');
    if (!sw) return;
    if (sw.classList.contains('on') !== on) sw.classList.toggle('on', on);
    var state = on ? 'true' : 'false';
    if (sw.getAttribute('aria-checked') !== state) sw.setAttribute('aria-checked', state);
    var text = on ? 'On' : 'Off';
    if (sw.textContent !== text) sw.textContent = text;
  }

  function toggle() {
    on = !on;
    keep(HUD_KEY, on ? '1' : '0');
    apply();
  }

  function hudRow() {
    var row = document.createElement('div');
    row.className = 'row';
    row.setAttribute('data-row', 'hud');

    var label = document.createElement('span');
    label.id = 'lbl-hud';
    label.textContent = 'Launcher HUD';

    var sw = document.createElement('button');
    sw.className = 'sw';
    sw.id = 'set-hud';
    sw.type = 'button';
    sw.setAttribute('role', 'switch');
    sw.setAttribute('aria-labelledby', 'lbl-hud');
    sw.addEventListener('click', function (e) {
      e.preventDefault();
      e.stopPropagation();
      toggle();
    });

    var note = document.createElement('small');
    note.className = 'note';
    note.textContent = 'The slate skin on the game\'s menus, cards and the Town Map. Off brings back the game\'s own look.';

    row.appendChild(label);
    row.appendChild(sw);
    row.appendChild(note);
    return row;
  }

  function wipCard() {
    var card = document.createElement('div');
    card.className = 'row hud-wip';
    card.setAttribute('data-row', 'hud-wip');

    var tag = document.createElement('span');
    tag.className = 'hud-wip-tag';
    tag.textContent = 'Work in progress';

    var note = document.createElement('small');
    note.className = 'note';
    note.textContent = 'Device and finish: the new HUD brings its own casing, so these two wait for their own pass.';

    card.appendChild(tag);
    card.appendChild(note);
    return card;
  }

  /* our row and card go into the Interface body only, and only on the tab the panel is drawing */
  var patching = false;
  function patch() {
    if (patching) return false;
    var p = panel();
    if (!p || p.hidden) return false;
    var tab = p.querySelector('.tabs [data-tab="interface"]');
    if (tab && !tab.classList.contains('on')) return false;
    var body = p.querySelector('.window > .body');
    if (!body) return false;
    patching = true;
    try {
      if (!document.getElementById('set-hud')) body.insertBefore(hudRow(), body.firstChild);
      if (!body.querySelector('[data-row="hud-wip"]')) {
        var wip = wipCard();
        var anchor = body.querySelector('[data-row="deviceFinish"]') || body.querySelector('[data-row="device"]');
        if (anchor) anchor.after(wip);
        else body.appendChild(wip);
      }
    } finally {
      patching = false;
    }
    apply();
    return true;
  }

  var queued = false;
  function queue() {
    if (queued) return;
    queued = true;
    Promise.resolve().then(function () { queued = false; pad(); });
  }

  /* the game redraws the Interface body on a tab switch and on every setting change, but both always
     come from a click, a key or an input inside the panel: that is what we listen for. The slow timer is
     only a safety net while the panel is open, and it stops the moment the panel closes. */
  function pad() {
    if (!showing()) return;
    patch();
  }

  function start() {
    apply();
    patch();

    document.addEventListener('click', function (e) {
      var p = panel();
      if (p && e.target instanceof Node && p.contains(e.target)) queue();
    }, true);

    document.addEventListener('change', function (e) {
      var p = panel();
      if (p && e.target instanceof Node && p.contains(e.target)) queue();
    }, true);

    document.addEventListener('input', function (e) {
      var p = panel();
      if (p && e.target instanceof Node && p.contains(e.target)) queue();
    }, true);

    setInterval(pad, 1000);
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
  else start();
})();
