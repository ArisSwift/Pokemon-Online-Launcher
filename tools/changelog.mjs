// The launcher's changelog, in the one file the app reads at launch.
//
// `node tools/changelog.mjs` walks the tags and gives any version the file does not
// have yet the subjects of its own commits, with the machinery left out. A version
// already written here is never touched, so the words stay yours once they are good.
// An empty list hides that version from the window; delete a key to have it built
// again from git.
//
//   node tools/changelog.mjs            add the versions that are missing
//   node tools/changelog.mjs --dry-run  say what it would add, write nothing

import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const file = join(root, 'changelog.json');
const dry = process.argv.includes('--dry-run');

const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 64 << 20 }).trim();

// What no player wants to read: the version bumps, work that never reaches them, and a
// revert whose pair is already in the list.
const QUIET = /^(chore|ci|test|docs|build|style)(\([^)]*\))?:|^(dev|changelog|merge|revert)\b/i;
// A subject as a line for players: the type and scope come off, the first letter goes up.
const line = (subject) =>
  subject
    .replace(/^[a-z]+(\([^)]*\))?!?:\s*/i, '')
    .replace(/^./, (c) => c.toUpperCase())
    .trim();

const entries = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : {};
const order = (v) => v.split('.').map((n) => parseInt(n, 10) || 0);
const tags = git('tag', '-l', 'v*')
  .split('\n')
  .filter(Boolean)
  .map((t) => t.replace(/^v/, ''))
  .sort((a, b) => {
    const x = order(a), y = order(b);
    for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) - (y[i] || 0);
    return 0;
  });

const added = [];
for (let i = 0; i < tags.length; i++) {
  const version = tags[i];
  if (version in entries) continue;
  const from = i > 0 ? `v${tags[i - 1]}` : null;
  const to = `v${version}`;
  const log = from ? git('log', '--no-merges', '--format=%s', `${from}..${to}`) : '';
  const lines = log
    .split('\n')
    .filter((s) => s && !QUIET.test(s))
    .map(line)
    .filter(Boolean);
  entries[version] = lines;
  added.push(`${version} (${lines.length} line${lines.length === 1 ? '' : 's'})`);
}

if (!added.length) {
  console.log('changelog.json: nothing new to add');
} else {
  // Newest first, the way the window reads it.
  const sorted = {};
  for (const key of Object.keys(entries).filter((k) => k !== '_about').sort((a, b) => {
    const x = order(a), y = order(b);
    for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] || 0) !== (y[i] || 0)) return (y[i] || 0) - (x[i] || 0);
    return 0;
  })) sorted[key] = entries[key];
  const out = { _about: entries._about ?? undefined, ...sorted };
  if (dry) {
    console.log('would add:', added.join(', '));
  } else {
    writeFileSync(file, JSON.stringify(out, null, 2) + '\n');
    console.log(`changelog.json: added ${added.join(', ')}`);
  }
}
