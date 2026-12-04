// The stall's prices, in the game's own arithmetic (packages/net/src/collector.ts,
// packages/sim/src/stall-site.ts). Kept apart from the panel so a test can run it:
// nothing here touches the page.
(function (root) {
  var TEMPERS = ['plain', 'timid', 'shy', 'calm', 'gentle', 'curious', 'bold', 'brash', 'fierce', 'bashful',
    'lazy', 'playful', 'proud', 'stubborn', 'sly', 'hasty', 'loyal', 'vain', 'moody'];
  var ROLES = ['bruiser', 'sweeper', 'skirmisher', 'tank', 'support', 'control'];
  var SUITS = {
    bruiser: ['fierce', 'brash', 'bold', 'stubborn', 'proud'],
    sweeper: ['brash', 'bold', 'curious', 'hasty'],
    skirmisher: ['curious', 'bold', 'timid', 'playful', 'hasty'],
    tank: ['calm', 'gentle', 'plain', 'stubborn', 'lazy'],
    support: ['gentle', 'calm', 'shy', 'loyal'],
    control: ['calm', 'shy', 'curious', 'sly', 'vain']
  };
  var PRIZED = { 147: 'd147', 148: 'd148', 149: 'd149' };
  var OAK_BANDS = [[190, 50], [120, 100], [60, 200], [30, 350], [0, 600]];

  // The game's numbers. Every one is a knob in the panel's rates face.
  var DEFAULTS = {
    d147: 4000, d148: 7000, d149: 14000, otherShiny: 2500, otherTitan: 1500, round: 50,
    low: 0.5, high: 2.5, suits: 1.3, shiny: 2, tier: [1, 1.25, 1.6],
    oakPotential: 0.2, oakLevel: 1 / 200, oakShiny: 1.5, oakTier: [1, 1.1, 1.25], oakRound: 10,
    listBase: 500, listLevel: 100, itemFallback: 100
  };

  var clamp = function (v) { return Math.max(0, Math.min(1, v)); };
  var roundTo = function (n, step) { return Math.round(n / (step || 1)) * (step || 1); };
  var tierOf = function (v) { var n = Number(v); return n === 1 || n === 2 ? n : 0; };

  // Half the grade budget, half the two best letters (collector.ts potentialOf).
  function potential(grades) {
    if (!grades || grades.length !== 6) return 0;
    var sum = 0, i;
    for (i = 0; i < 6; i++) sum += grades[i];
    var top = grades.slice().sort(function (a, b) { return b - a; });
    return Math.round((0.5 * clamp((sum - 12) / 6) + 0.5 * clamp((top[0] + top[1] - 6) / 6)) * 100) / 100;
  }

  function temperName(n) { return TEMPERS[typeof n === 'number' ? n : 0] || TEMPERS[0]; }
  function fits(role, nature) { return !!(role && (SUITS[role] || []).indexOf(nature) >= 0); }

  // What Ryoma pays (collector.ts appraise): the prized line, else a shiny or a titan.
  // Null when he would not buy it at all.
  function ryoma(mon, role, R) {
    var shiny = mon.shiny === true, tier = tierOf(mon.tier);
    var base = R[PRIZED[mon.national]] || (shiny ? R.otherShiny : tier === 2 ? R.otherTitan : 0);
    if (!base) return null;
    var p = potential(mon.grades);
    var raw = base * (R.low + (R.high - R.low) * p);
    if (fits(role, temperName(mon.nature))) raw *= R.suits;
    if (shiny) raw *= R.shiny;
    raw *= R.tier[tier] || 1;
    return roundTo(raw, R.round);
  }

  // What Professor Oak pays (collector.ts professorOffer): by catch rate, never an egg
  // and never a legendary. Null when he would not buy it.
  function oak(mon, rate, legend, R) {
    if (mon.egg || legend || !rate || rate < 1) return null;
    var base = OAK_BANDS[OAK_BANDS.length - 1][1], i;
    for (i = 0; i < OAK_BANDS.length; i++) {
      if (rate >= OAK_BANDS[i][0]) { base = OAK_BANDS[i][1]; break; }
    }
    var p = potential(mon.grades);
    var level = Math.max(1, Math.min(100, mon.level || 1));
    var raw = base * (1 + R.oakPotential * p) * (1 + R.oakLevel * level);
    if (mon.shiny === true) raw *= R.oakShiny;
    raw *= R.oakTier[tierOf(mon.tier)] || 1;
    return roundTo(raw, R.oakRound);
  }

  // The stall's cut (sim stall-site.ts taxOn): a flat percent, floored.
  function taxOn(price, tax) {
    var t = Math.max(0, Math.min(20, Math.floor(tax || 0)));
    return { tax: t, levy: Math.floor(price * t / 100), net: price - Math.floor(price * t / 100) };
  }

  // What the game starts a lot at (apps/web/src/stall-ui.ts), and the Mart's half back.
  function lotStart(level, R) { return R.listBase + Math.max(1, Math.min(100, level || 1)) * R.listLevel; }
  function buyback(price) { return Math.floor((price || 0) / 2); }

  var API = {
    TEMPERS: TEMPERS, ROLES: ROLES, SUITS: SUITS, DEFAULTS: DEFAULTS, OAK_BANDS: OAK_BANDS,
    potential: potential, temperName: temperName, fits: fits,
    ryoma: ryoma, oak: oak, taxOn: taxOn, lotStart: lotStart, buyback: buyback, roundTo: roundTo
  };
  root.PCZ_MATH = API;
  if (typeof module !== 'undefined' && module.exports) module.exports = API;
})(typeof window !== 'undefined' ? window : globalThis);
