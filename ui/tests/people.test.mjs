import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { another, LOOKS, lookText, nameProblem, parseLook, passwordProblem, seedFor, sharesLine, sharesOf, stateWords, strangers, toggleUser } from '../src/people.ts';

test('a look names a style and a face in it; a missing one is chosen by the name, always the same', () => {
  assert.deepEqual(parseLook('moods', 'ada'), { style: 'moods', variant: 0 });
  assert.deepEqual(parseLook('shape-face-12', 'ada'), { style: 'shape-face', variant: 12 });
  assert.deepEqual(parseLook('initial-face', 'ada'), { style: 'initial-face', variant: 0 });
  for (const odd of [null, undefined, '', 'nothing-like-it', 'moods-', '../x', 'moods-99999']) {
    const chosen = parseLook(odd, 'ada');
    assert.ok(LOOKS.some(l => l.id === chosen.style) && chosen.variant === 0, String(odd));
    assert.deepEqual(parseLook(odd, 'ada'), chosen);
  }
  // Different names do not all land on one style.
  assert.ok(new Set(['ada', 'grace', 'linus', 'margaret', 'tim', 'backup', 'kids', 'guest'].map(n => parseLook(null, n).style)).size >= 3);
  assert.equal(lookText('moods', 0), 'moods');
  assert.equal(lookText('moods', 3), 'moods-3');
  assert.equal(seedFor('ada', 0), 'ada');
  assert.equal(seedFor('ada', 3), 'ada#3');
  assert.equal(another('moods', 'ada'), 'moods-1');
  assert.equal(another('moods-1', 'ada'), 'moods-2');
  assert.equal(another('moods-9999', 'ada'), 'moods');
  // What the router accepts as a look: lowercase letters, digits and dashes, 32 at most.
  for (const l of LOOKS) assert.match(lookText(l.id, 9999), /^[a-z0-9-]{1,32}$/);
});

test('every style offered is one the package has, and in the public domain', () => {
  for (const l of LOOKS) {
    const file = new URL(`../node_modules/@dicebear/styles/dist/${l.id}.min.json`, import.meta.url);
    assert.ok(fs.existsSync(file), `${l.id} is not in @dicebear/styles`);
    const meta = JSON.parse(fs.readFileSync(file, 'utf8')).meta;
    assert.equal(meta.license.name, 'CC0 1.0', `${l.id} is under ${meta.license.name}: its artist would need crediting`);
  }
  const face = fs.readFileSync(new URL('../src/Face.tsx', import.meta.url), 'utf8');
  for (const l of LOOKS) assert.ok(face.includes(`'@dicebear/styles/${l.id}.json'`), `Face.tsx does not draw ${l.id}`);
  assert.equal((face.match(/@dicebear\/styles\//g) || []).length, LOOKS.length, 'no style is bundled that is not offered');
});

test('names and passwords are checked before they are sent', () => {
  assert.equal(nameProblem('ada', ['grace']), '');
  assert.equal(nameProblem('_svc-2', []), '');
  assert.match(nameProblem('', []), /Give the person a name/);
  for (const bad of ['Ada', '2fast', 'a b', 'ünï', 'x'.repeat(33), '@staff', 'a;b']) assert.match(nameProblem(bad, []), /lowercase/, bad);
  assert.match(nameProblem('root', []), /belongs to the system/);
  assert.match(nameProblem('ada', ['ada']), /already a person named ada/);
  const limits = { passwordMin: 8, passwordMax: 127 };
  assert.equal(passwordProblem('correct horse', 'correct horse', limits), '');
  assert.equal(passwordProblem('pässwörd', 'pässwörd', limits), '', 'eight characters, however they are stored');
  assert.match(passwordProblem('short', 'short', limits), /at least 8/);
  assert.match(passwordProblem('x'.repeat(128), 'x'.repeat(128), limits), /127/);
  assert.match(passwordProblem('two\nlines ok', 'two\nlines ok', limits), /line breaks/);
  assert.match(passwordProblem('correct horse', 'correct horsf', limits), /not the same/);
});

test('which shares a person can open', () => {
  const shares = [
    { name: 'household', guest: false, users: ['ada', 'grace'] },
    { name: 'scans', guest: false, users: [] },
    { name: 'archive', guest: true, users: [] },
    { name: 'office', guest: false, users: ['grace', '@staff'] },
  ];
  assert.deepEqual(sharesOf('ada', shares), { named: ['household'], open: ['scans'] });
  assert.equal(sharesLine('ada', shares, true), 'Opens household and scans');
  assert.equal(sharesLine('grace', shares, true), 'Opens household, office and scans');
  assert.equal(sharesLine('linus', [shares[0], shares[2]], true), 'No share lets them in yet');
  assert.equal(sharesLine('linus', [shares[1]], true), 'Opens scans');
  assert.equal(sharesLine('ada', shares, false), 'File sharing is off');
  const people = [{ name: 'ada', state: 'ok', made: true }, { name: 'grace', state: 'ok', made: true }];
  assert.deepEqual(strangers(['ada', 'grcae', '@staff', 'tim'], people), ['grcae', 'tim']);
  assert.deepEqual(strangers([], people), []);
});

test('a name is put on a share’s list and taken off again', () => {
  assert.equal(toggleUser('', 'ada'), 'ada');
  assert.equal(toggleUser('grace', 'ada'), 'grace, ada');
  assert.equal(toggleUser('grace,  ada ,linus', 'ada'), 'grace, linus');
  assert.equal(toggleUser('ada', 'ada'), '');
});

test('a state in words', () => {
  assert.deepEqual(['ok', 'disabled', 'no-password'].map(s => stateWords(s)), [{ text: 'Can sign in', tone: 'up' }, { text: 'Switched off', tone: 'down' }, { text: 'No password', tone: 'pending' }]);
});
