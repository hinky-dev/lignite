import test from 'node:test';
import assert from 'node:assert/strict';
import { ipv6Active, ipv6Order, ipv6Part, makeFirst, ordinal } from '../src/ipv6.ts';

const cfg = (over = {}) => ({ ipv6: { enabled: true }, portal: { enabled: false, networks: [] }, ...over });
const lan = { name: 'LAN', kind: 'lan', ipv6: true };
const wan = { name: 'WAN', kind: 'wan', ipv6: true };

test('which networks take part in IPv6', () => {
  assert.deepEqual(ipv6Part(cfg(), lan), { takes: true, text: 'Hands addresses to devices' });
  assert.deepEqual(ipv6Part(cfg(), wan), { takes: true, text: 'Asks the provider' });
  assert.equal(ipv6Part(cfg({ ipv6: { enabled: false } }), lan).takes, false);
  assert.equal(ipv6Part(cfg(), { ...lan, ipv6: false }).text, 'Switched off for this network');
  assert.equal(ipv6Part(cfg(), { ...wan, ipv6: false }).takes, false);
});

test('networks a plugin keeps out, or behind the guest portal, never take part', () => {
  const fx = { noIpv6Zones: ['LAN'], noIpv6By: { LAN: 'Tor' } };
  assert.deepEqual(ipv6Part(cfg(), lan, fx), { takes: false, text: 'None: this network is behind Tor' });
  assert.equal(ipv6Part(cfg(), { ...lan, name: 'Guest' }, fx).takes, true);
  assert.equal(ipv6Part(cfg(), lan, { noIpv6Zones: ['LAN'] }).text, 'None: a plugin keeps this network out');
  const portal = cfg({ portal: { enabled: true, networks: ['LAN'] } });
  assert.equal(ipv6Part(portal, lan).text, 'None: this network is behind the guest portal');
  assert.equal(ipv6Part(cfg({ portal: { enabled: false, networks: ['LAN'] } }), lan).takes, true, 'a portal that is off holds nothing back');
});

test('a plugin can rule IPv6 out altogether', () => {
  const fx = { ipv6Off: 'Tor carries no IPv6 here.', ipv6OffBy: 'Tor' };
  assert.equal(ipv6Active(cfg(), fx), false);
  assert.deepEqual(ipv6Part(cfg(), lan, fx), { takes: false, text: 'Off while Tor rules it out' });
  assert.equal(ipv6Part(cfg(), wan, fx).takes, false);
  assert.equal(ipv6Part(cfg(), lan, { ipv6Off: 'no' }).text, 'Off: a plugin rules it out');
  assert.equal(ipv6Active(cfg()), true);
  assert.deepEqual(ipv6Order(cfg(), [wan, lan], fx), []);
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
