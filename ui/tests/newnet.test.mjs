import test from 'node:test';
import assert from 'node:assert/strict';
import { internetOffer, internetRule } from '../src/newnet.ts';

const nets = [{ name: 'WAN', kind: 'wan' }, { name: 'LAN', kind: 'lan' }, { name: 'Lab', kind: 'lan' }];
const rule = (over = {}) => ({ source: 'LAN', destination: 'WAN', action: 'Allow', enabled: true, ...over });

test('a new local network is offered a rule to the internet', () => {
  assert.equal(internetOffer({ networks: nets, rules: [rule()] }, 'Lab'), 'WAN');
  assert.deepEqual(internetRule('Lab', 'WAN', 'abc'), { id: 'abc', name: 'Lab internet access', source: 'Lab', destination: 'WAN', protocol: 'Any', port: 'Any', action: 'Allow', enabled: true });
});

test('nothing is offered when there is nothing to add', () => {
  const offer = (rules, name = 'Lab', networks = nets) => internetOffer({ networks, rules }, name);
  assert.equal(offer([rule({ source: 'Lab' })]), null, 'a rule already lets it out');
  assert.equal(offer([rule({ source: 'Any' })]), null, 'so does a rule for every network');
  assert.equal(offer([rule({ source: 'Lab', destination: 'Any' })]), null);
  assert.equal(offer([], 'WAN'), null, 'an upstream network needs no way out');
  assert.equal(offer([], 'Lab', nets.filter(n => n.kind !== 'wan')), null, 'no upstream network to reach');
  assert.equal(offer([], 'Nowhere'), null);
});

test('a rule that does not really let the network out does not count', () => {
  const offer = rules => internetOffer({ networks: nets, rules }, 'Lab');
  assert.equal(offer([rule({ source: 'Lab', enabled: false })]), 'WAN', 'switched off');
  assert.equal(offer([rule({ source: 'Lab', action: 'Block' })]), 'WAN', 'a block');
  assert.equal(offer([rule({ source: 'Lab', sourceAddress: '192.168.12.5' })]), 'WAN', 'one device only');
  assert.equal(offer([rule({ source: 'Lab', destination: 'LAN' })]), 'WAN', 'to another local network');
});
