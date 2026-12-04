// The pricing card's arithmetic, checked against the game's own code
// (packages/net/src/collector.ts, packages/sim/src/stall-site.ts) by hand.
// Run: node tests/pricing.test.js
const assert = require('node:assert/strict');
const M = require('../assets/pricing/math.js');
const R = M.DEFAULTS;

const mon = (o) => Object.assign({ national: 147, level: 1, grades: [3, 3, 3, 3, 3, 3], nature: 0, shiny: false, tier: 0 }, o);
const grade = (g) => [g, g, g, g, g, g];

let n = 0;
const is = (got, want, why) => { assert.equal(got, want, why); n++; };

// potentialOf: half the budget (12 to 18), half the two best letters (C C to S S)
is(M.potential(grade(3)), 0.5, 'all C is the middle');
is(M.potential(grade(6)), 1, 'all S is perfect');
is(M.potential(grade(0)), 0, 'all F is nothing');
is(M.potential([6, 6, 0, 0, 0, 0]), 0.5, 'two S and nothing else: budget 0, top pair 1');

// appraise: base × (0.5 + 2 × potential) × temper × shiny × tier, to ₽50
is(M.ryoma(mon({}), 'bruiser', R), 6000, 'Dratini, all C, plain temper, 4000 × 1.5');
is(M.ryoma(mon({ nature: 6 }), 'bruiser', R), 7800, 'bold suits a bruiser: × 1.3');
is(M.ryoma(mon({ nature: 6, shiny: true }), 'bruiser', R), 15600, 'a prized line keeps its base, then × 2');
is(M.ryoma(mon({ national: 149, grades: grade(6), nature: 15 }), 'sweeper', R), 45500, 'Dragonite, all S, hasty: 14000 × 2.5 × 1.3');
is(M.ryoma(mon({ national: 25 }), 'skirmisher', R), null, 'Pikachu is not one Ryoma buys');
is(M.ryoma(mon({ national: 25, shiny: true, nature: 15 }), 'skirmisher', R), 9750, 'a shiny Pikachu: 2500 × 1.5 × 1.3 × 2');
is(M.ryoma(mon({ national: 74, tier: 2 }), 'bruiser', R), 3600, 'a plain titan: 1500 × 1.5 × 1.6');

// professorOffer: catch-rate base × (1 + .2 potential) × (1 + level/200) × shiny × tier, to ₽10
is(M.oak(mon({ national: 25, level: 18 }), 190, false, R), 60, 'Pikachu at 18: 50 × 1.1 × 1.09');
is(M.oak(mon({ national: 25, level: 100, grades: grade(6), shiny: true }), 190, false, R), 140,
  'a perfect shiny Pikachu at 100: 50 × 1.2 × 1.5 × 1.5');
is(M.oak(mon({ national: 150 }), 3, true, R), null, 'no legendary');
is(M.oak(mon({ egg: true }), 190, false, R), null, 'no egg');

// the stall's cut: a flat percent of each sale, floored (stall-site.ts taxOn)
const t = M.taxOn(1000, 3);
is(t.levy, 30, '3% of 1000');
is(t.net, 970, 'what lands in the pocket');
is(M.taxOn(1000, 25).tax, 20, 'the permit caps the tax at 20%');

// what the game starts a lot at, and the Mart's half back
is(M.lotStart(22, R), 2700, '500 + 100 a level');
is(M.buyback(300), 150, 'half the Mart price');

console.log(`${n} checks pass`);
