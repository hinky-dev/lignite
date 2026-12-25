import test from 'node:test';
import assert from 'node:assert/strict';
import { ipv6Active, ipv6Order, ipv6Part, makeFirst, ordinal } from '../src/ipv6.ts';

const cfg = (over = {}) => ({ ipv6: { enabled: true }, tor: { scope: 'off', networks: [], routerTraffic: 'direct' }, portal: { enabled: false, networks: [] }, ...over });
const lan = { name: 'LAN', kind: 'lan', ipv6: true };
const wan = { name: 'WAN', kind: 'wan', ipv6: true };

test('which networks take part in IPv6', () => {
  assert.deepEqual(ipv6Part(cfg(), lan), { takes: true, text: 'Hands addresses to devices' });
  assert.deepEqual(ipv6Part(cfg(), wan), { takes: true, text: 'Asks the provider' });
  assert.equal(ipv6Part(cfg({ ipv6: { enabled: false } }), lan).takes, false);
  assert.equal(ipv6Part(cfg(), { ...lan, ipv6: false }).text, 'Switched off for this network');
  assert.equal(ipv6Part(cfg(), { ...wan, ipv6: false }).takes, false);
});

test('networks behind Tor or the guest portal never take part', () => {
  const tor = cfg({ tor: { scope: 'networks', networks: ['LAN'], routerTraffic: 'direct' } });
  assert.deepEqual(ipv6Part(tor, lan), { takes: false, text: 'None: this network is behind Tor' });
  assert.equal(ipv6Part(tor, { ...lan, name: 'Guest' }).takes, true);
  const portal = cfg({ portal: { enabled: true, networks: ['LAN'] } });
  assert.equal(ipv6Part(portal, lan).text, 'None: this network is behind the guest portal');
  assert.equal(ipv6Part(cfg({ portal: { enabled: false, networks: ['LAN'] } }), lan).takes, true, 'a portal that is off holds nothing back');
});

test('sending everything through Tor rules IPv6 out', () => {
  for (const tor of [{ scope: 'all', networks: [], routerTraffic: 'direct' }, { scope: 'off', networks: [], routerTraffic: 'tor' }]) {
    assert.equal(ipv6Active(cfg({ tor })), false);
    assert.equal(ipv6Part(cfg({ tor }), lan).takes, false);
    assert.equal(ipv6Part(cfg({ tor }), wan).takes, false);
  }
  assert.equal(ipv6Active(cfg()), true);
});

const nets = [wan, lan, { name: 'Guest', kind: 'lan', ipv6: true }, { name: 'IoT', kind: 'lan', ipv6: true }];

test('the order networks are given a share of the block', () => {
  assert.deepEqual(ipv6Order(cfg(), nets), ['LAN', 'Guest', 'IoT'], 'as listed when nothing is chosen');
  assert.deepEqual(ipv6Order(cfg({ ipv6: { enabled: true, order: ['IoT'] } }), nets), ['IoT', 'LAN', 'Guest']);
  assert.deepEqual(ipv6Order(cfg({ ipv6: { enabled: true, order: ['Guest', 'IoT'] } }), nets), ['Guest', 'IoT', 'LAN']);
  // A network that takes no part has no place in line, even when named.
  const portal = cfg({ ipv6: { enabled: true, order: ['Guest'] }, portal: { enabled: true, networks: ['Guest'] } });
  assert.deepEqual(ipv6Order(portal, nets), ['LAN', 'IoT']);
  assert.deepEqual(ipv6Order(cfg({ ipv6: { enabled: false } }), nets), []);
});

test('putting a network first keeps the others in place', () => {
  assert.deepEqual(makeFirst(cfg(), nets, 'IoT'), ['IoT', 'LAN', 'Guest']);
  const again = cfg({ ipv6: { enabled: true, order: ['IoT', 'LAN', 'Guest'] } });
  assert.deepEqual(makeFirst(again, nets, 'Guest'), ['Guest', 'IoT', 'LAN']);
  assert.deepEqual(makeFirst(again, nets, 'IoT'), ['IoT', 'LAN', 'Guest'], 'already first: nothing moves');
});

test('ordinals', () => {
  assert.deepEqual([1, 2, 3, 4, 11, 12, 13, 21, 22].map(ordinal), ['1st', '2nd', '3rd', '4th', '11th', '12th', '13th', '21st', '22nd']);
});
