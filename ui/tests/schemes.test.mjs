import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { DEFAULT_SCHEME, readScheme, SCHEME_INFO, schemeAttribute, SCHEMES, zoneColor, zoneVariable } from '../src/schemes.ts';

const css = readFileSync(new URL('../src/style.css', import.meta.url), 'utf8');
/** The declarations the stylesheet makes for a scheme: on :root for the first, under data-scheme for the rest. */
function declared(scheme) {
  const opening = scheme === DEFAULT_SCHEME ? ':root{color-scheme:light dark;' : `:root[data-scheme=${scheme}]{`;
  const start = css.indexOf(opening);
  assert.notEqual(start, -1, `the stylesheet has no rule for ${scheme}`);
  return css.slice(start + opening.length, css.indexOf('}', start));
}
const value = (block, name) => block.match(new RegExp(`--${name}:([^;}]+)`))?.[1];

test('a stored scheme is used if it is one, and the first scheme otherwise', () => {
  assert.deepEqual([null, undefined, '', 'Ember', 'violet'].map(readScheme), Array(5).fill('ember'));
  assert.deepEqual(SCHEMES.map(readScheme), SCHEMES);
  // The first scheme leaves the page unmarked, so the stylesheet's own values stand.
  assert.deepEqual(SCHEMES.map(schemeAttribute), [null, 'glacier', 'beacon']);
});

test('networks take the colours of the scheme in use, and start again after the last', () => {
  assert.equal(zoneColor(0), SCHEME_INFO.ember.zones[0]);
  assert.equal(zoneColor(1, 'glacier'), SCHEME_INFO.glacier.zones[1]);
  assert.equal(zoneColor(6, 'beacon'), SCHEME_INFO.beacon.zones[0]);
  assert.equal(zoneColor(-1, 'beacon'), SCHEME_INFO.beacon.zones[5]);
  assert.deepEqual([0, 5, 6, -1].map(zoneVariable), ['var(--zone-0)', 'var(--zone-5)', 'var(--zone-0)', 'var(--zone-5)']);
});

test('the stylesheet and the map agree on every scheme', () => {
  for (const id of SCHEMES) {
    const s = SCHEME_INFO[id], block = declared(id);
    assert.equal(s.zones.length, 6, `${id} has six network colours`);
    assert.equal(new Set(s.zones).size, 6, `${id} gives each network a colour of its own`);
    s.zones.forEach((c, i) => assert.equal(value(block, `zone-${i}`), c, `${id} network ${i}`));
    assert.equal(value(block, 'map-device'), s.map.device, `${id} device`);
    assert.equal(value(block, 'map-unseen'), s.map.unseen, `${id} unseen device`);
    assert.equal(value(block, 'allow'), s.map.allow, `${id} allow`);
    assert.equal(value(block, 'block'), s.map.block, `${id} block`);
    assert.equal(value(block, 'mark-blend'), s.markBlend, `${id} mark`);
    assert.equal(value(block, 'word-blend'), s.wordBlend, `${id} name`);
    // The sample on the System page stands on the sidebar's colour.
    assert.ok(block.includes(`:${s.sidebar};`), `${id} sidebar colour ${s.sidebar} is one of the scheme's surfaces`);
  }
});

test('every scheme defines the same variables, so none falls back to another scheme', () => {
  const names = id => [...declared(id).matchAll(/--([a-z0-9-]+):/g)].map(m => m[1]).filter(n => n !== 'surface').sort();
  const first = names(DEFAULT_SCHEME);
  assert.ok(first.length > 300);
  for (const id of SCHEMES.slice(1)) assert.deepEqual(names(id), first, id);
});
