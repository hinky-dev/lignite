import test from 'node:test';
import assert from 'node:assert/strict';
import { buildNav, flatten, placeOf } from '../src/nav.ts';

const core = [
  { id: 'overview', label: 'Overview', section: 'workspace' },
  { id: 'firewall', label: 'Firewall', section: 'workspace' },
  { id: 'portal', label: 'Guest portal', section: 'workspace' },
  { id: 'system', label: 'System', section: 'system' },
  { id: 'plugins', label: 'Plugins', section: 'system', parent: 'system' },
];
const ids = nodes => nodes.map(n => n.id);
const plugin = (id, nav = {}) => ({ id, label: id, section: 'workspace', ...nav });

test('the core pages alone', () => {
  const nav = buildNav(core, []);
  assert.deepEqual(ids(nav.workspace), ['overview', 'firewall', 'portal']);
  assert.deepEqual(ids(nav.system), ['system']);
  assert.deepEqual(ids(nav.system[0].children), ['plugins']);
  assert.deepEqual(ids(flatten(nav.system)), ['system', 'plugins']);
  assert.deepEqual(nav.misplaced, []);
  assert.equal(placeOf(nav, 'plugins'), 'under System');
  assert.equal(placeOf(nav, 'overview'), 'at the top of the navigation');
});

test('a plugin goes where it says', () => {
  // Top level, after a named sibling.
  let nav = buildNav(core, [plugin('tor', { after: 'portal' })]);
  assert.deepEqual(ids(nav.workspace), ['overview', 'firewall', 'portal', 'tor']);
  assert.equal(nav.workspace[3].plugin, true);
  assert.equal(placeOf(nav, 'tor'), 'at the top level, after Guest portal');
  nav = buildNav(core, [plugin('tor', { after: 'overview' })]);
  assert.deepEqual(ids(nav.workspace), ['overview', 'tor', 'firewall', 'portal']);
  // No sibling named, or one that is not there: at the end.
  assert.deepEqual(ids(buildNav(core, [plugin('x', { after: 'nowhere' })]).workspace), ['overview', 'firewall', 'portal', 'x']);
  // Under a core page, in either section; it takes its parent's section.
  nav = buildNav(core, [plugin('upnp', { parent: 'firewall' }), plugin('backup', { parent: 'system', after: 'plugins' })]);
  assert.deepEqual(ids(nav.workspace[1].children), ['upnp']);
  assert.deepEqual(ids(nav.system[0].children), ['plugins', 'backup']);
  assert.equal(nav.system[0].children[1].section, 'system');
  assert.equal(placeOf(nav, 'upnp'), 'under Firewall');
});

test('a plugin can sit under another plugin, whatever the order', () => {
  const nav = buildNav(core, [plugin('child', { parent: 'media' }), plugin('media')]);
  assert.deepEqual(ids(nav.workspace), ['overview', 'firewall', 'portal', 'media']);
  assert.deepEqual(ids(nav.workspace[3].children), ['child']);
  assert.deepEqual(nav.misplaced, []);
});

test('a plugin that cannot go where it says is still shown, and says why', () => {
  // A parent that is not there.
  let nav = buildNav(core, [plugin('lost', { parent: 'nowhere' })]);
  assert.deepEqual(ids(nav.workspace), ['overview', 'firewall', 'portal', 'lost']);
  assert.match(nav.misplaced[0].why, /no item named nowhere/);
  // Three levels deep.
  nav = buildNav(core, [plugin('deep', { parent: 'plugins' })]);
  assert.deepEqual(ids(nav.workspace).at(-1), 'deep');
  assert.match(nav.misplaced[0].why, /two levels deep/);
  // Two plugins naming each other.
  nav = buildNav(core, [plugin('a', { parent: 'b' }), plugin('b', { parent: 'a' })]);
  assert.deepEqual(ids(nav.workspace).slice(-2), ['a', 'b']);
  assert.equal(nav.misplaced.length, 2);
  // A plugin with a core page's name does not replace it.
  nav = buildNav(core, [plugin('firewall')]);
  assert.equal(nav.workspace.filter(n => n.id === 'firewall').length, 1);
  assert.equal(nav.workspace[1].plugin, undefined);
  assert.match(nav.misplaced[0].why, /already has that name/);
});

test('a plugin at the top level joins the section of the item it follows', () => {
  const nav = buildNav(core, [plugin('os', { after: 'system' }), plugin('tor', { after: 'portal' }), plugin('lost', { after: 'nowhere' }), plugin('deep', { after: 'plugins' })]);
  assert.deepEqual(ids(nav.system), ['system', 'os'], 'after System, in the System section, and after its children');
  assert.deepEqual(ids(nav.system[0].children), ['plugins']);
  assert.deepEqual(ids(nav.workspace), ['overview', 'firewall', 'portal', 'tor', 'lost', 'deep'], 'one that follows nothing known, or something that is not at the top level, stays in the workspace');
  assert.equal(placeOf(nav, 'os'), 'at the top level, after System');
});
