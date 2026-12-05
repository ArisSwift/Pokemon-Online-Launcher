/* The launcher's switch inside the game's Settings > Interface.
 *
 * Our HUD is the slate skin every rule in hud.css hangs under (html.pmphud), so turning it off is taking
 * that class off: the game's own look comes back untouched. The switch lives in localStorage under pmp.hud.
 *
 * With the HUD on, the game's UI scale is pinned to 100% and its slider is disabled: the skin is drawn for
 * 100% only, and a scale it was not drawn for is broken spacing, not a preference. The value the player had
 * goes to pmp.hud.scale and comes back the moment the HUD is turned off.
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
  var SCALE_KEY = 'pmp.hud.scale';
  var on = true;
  try { on = localStorage.getItem(HUD_KEY) !== '0'; } catch (e) { /* storage blocked: this visit only */ }

  function saved(k) { try { return localStorage.getItem(k); } catch (e) { return null; } }
  function keep(k, v) { try { localStorage.setItem(k, v); } catch (e) { /* this visit only */ } }
  function drop(k) { try { localStorage.removeItem(k); } catch (e) { /* this visit only */ } }

  function panel() { return document.getElementById('settings'); }
  function panelBody() {
    var p = panel();
    return p ? p.querySelector('.window > .body') : null;
  }
  function showing() {
    var p = panel();
    return !!p && !p.hidden;
  }

  function scaleInput() { return document.getElementById('set-uiScale'); }

  function lockScale() {
    var input = scaleInput();
    if (!input) return;
    /* the game stores its own value; only nudge it once, when it is not already 100 */
    if (Number(input.value) !== 100) {
      if (saved(SCALE_KEY) === null) keep(SCALE_KEY, String(input.value));
      input.value = '100';
      try { input.dispatchEvent(new Event('input', { bubbles: true })); } catch (e) { /* stored elsewhere */ }
    }
    if (!input.disabled) input.disabled = true;
    if (input.getAttribute('aria-disabled') !== 'true') input.setAttribute('aria-disabled', 'true');
    var row = input.closest('.row');
    if (!row) return;
    if (!row.classList.contains('hud-scale-locked')) row.classList.add('hud-scale-locked');
    var note = row.querySelector('.note');
    if (note) {
      if (!note.dataset.hudOrig) note.dataset.hudOrig = note.textContent;
      var text = 'Locked at 100% while the new HUD is on. The HUD is drawn for 100% only.';
      if (note.textContent !== text) note.textContent = text;
    }
  }

  function unlockScale() {
    var input = scaleInput();
    if (!input) return;
    if (input.disabled) input.disabled = false;
    if (input.hasAttribute('aria-disabled')) input.removeAttribute('aria-disabled');
    var row = input.closest('.row');
    if (row) {
      if (row.classList.contains('hud-scale-locked')) row.classList.remove('hud-scale-locked');
      var note = row.querySelector('.note');
      if (note && note.dataset.hudOrig && note.textContent !== note.dataset.hudOrig) note.textContent = note.dataset.hudOrig;
    }
    var back = saved(SCALE_KEY);
    if (back !== null && Number(input.value) !== Number(back)) {
      input.value = back;
      try { input.dispatchEvent(new Event('input', { bubbles: true })); } catch (e) { /* stored elsewhere */ }
    }
    drop(SCALE_KEY);
  }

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
    if (on) lockScale();
    else unlockScale();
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
