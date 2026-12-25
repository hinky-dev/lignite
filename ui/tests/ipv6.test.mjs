import test from 'node:test';
import assert from 'node:assert/strict';
import { ipv6Active, ipv6Part } from '../src/ipv6.ts';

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
