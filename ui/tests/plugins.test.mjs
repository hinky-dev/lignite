import test from 'node:test';
import assert from 'node:assert/strict';
import { anyPluginOn, carryOver, dropFromPlugins, pluginOn, pluginState, renameInPlugins, setPluginEnabled } from '../src/plugins.ts';

const tor = { id: 'tor', settings: { scope: 'off', networks: [] }, zoneLists: ['networks'] };

test('switching a plugin on and off keeps its settings', () => {
  const cfg = { plugins: {} };
  setPluginEnabled(cfg, tor, false);
  assert.deepEqual(cfg.plugins, {}, 'switching off what was never on leaves no entry');
  setPluginEnabled(cfg, tor, true);
  assert.deepEqual(cfg.plugins.tor, { enabled: true, settings: { scope: 'off', networks: [] } });
  assert.notEqual(cfg.plugins.tor.settings, tor.settings, 'a copy, not the manifest itself');
  assert.equal(pluginOn(cfg, 'tor') && anyPluginOn(cfg), true);
  cfg.plugins.tor.settings.scope = 'all';
  setPluginEnabled(cfg, tor, false);
  assert.deepEqual(cfg.plugins.tor, { enabled: false, settings: { scope: 'all', networks: [] } });
  assert.equal(pluginOn(cfg, 'tor') || anyPluginOn(cfg), false);
  setPluginEnabled(cfg, tor, true);
  assert.equal(cfg.plugins.tor.settings.scope, 'all', 'what was chosen before is still there');
  assert.equal(pluginOn({ plugins: {} }, 'tor'), false);
  assert.equal(pluginOn({}, 'tor'), false);
});

test('how a plugin stands, in a word', () => {
  assert.deepEqual(pluginState({ problem: null }, false, false), { label: 'Off', tone: 'off' });
  assert.deepEqual(pluginState({ problem: null }, true, true), { label: 'On', tone: 'on' });
  assert.equal(pluginState({ problem: null }, true, false).label, 'On after you apply');
  assert.equal(pluginState({ problem: null }, false, true).label, 'Off after you apply');
  assert.deepEqual(pluginState({ problem: 'its program is a script' }, false, false), { label: 'Unusable', tone: 'problem' });
  assert.equal(pluginState({ problem: 'its program is missing' }, true, true).label, 'Cannot run');
});

test('settings that list networks follow the networks', () => {
  const cfg = { plugins: { tor: { enabled: true, settings: { scope: 'networks', networks: ['Guest', 'IoT'], note: 'Guest' } }, other: { enabled: true, settings: { networks: ['Guest'] } } } };
  renameInPlugins(cfg, [tor], 'Guest', 'Visitors');
  assert.deepEqual(cfg.plugins.tor.settings.networks, ['Visitors', 'IoT']);
  assert.equal(cfg.plugins.tor.settings.note, 'Guest', 'only what the manifest marks');
  assert.deepEqual(cfg.plugins.other.settings.networks, ['Guest'], 'only the plugins asked about');
  dropFromPlugins(cfg, [tor], 'IoT');
  assert.deepEqual(cfg.plugins.tor.settings.networks, ['Visitors']);
  // Nothing to do, nothing broken.
  renameInPlugins({ plugins: {} }, [tor], 'a', 'b');
  dropFromPlugins({ plugins: { tor: { enabled: true, settings: null } } }, [tor], 'a');
  dropFromPlugins({ plugins: { tor: { enabled: true, settings: { networks: 'all' } } } }, [tor], 'a');
});

test('an export from before plugins is brought up to date', () => {
  const old = { version: 1, networks: [], tor: { scope: 'networks', networks: ['Guest'], routerTraffic: 'direct', directNtp: true } };
  const now = carryOver(old);
  assert.equal(now.version, 2);
  assert.equal('tor' in now, false);
  assert.deepEqual(now.plugins.tor, { enabled: true, settings: old.tor });
  // Tor not in use: no plugin entry at all.
  assert.deepEqual(carryOver({ version: 1, tor: { scope: 'off', routerTraffic: 'direct' } }).plugins, {});
  assert.equal(carryOver({ version: 1, tor: { scope: 'off', routerTraffic: 'tor' } }).plugins.tor.enabled, true);
  assert.deepEqual(carryOver({ version: 1 }).plugins, {});
  // A current export is left exactly as it is.
  const current = { version: 2, plugins: { tor: { enabled: false, settings: {} } } };
  assert.equal(carryOver(current), current);
  assert.equal(carryOver(null), null);
});
