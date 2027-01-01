import test from 'node:test';
import assert from 'node:assert/strict';
import { ordinal, parseMetric, providesRoute, routeMetric, rulesForNewUpstream, upstreamCaption, upstreamMark, upstreamSentence, upstreamState, upstreams } from '../src/upstreams.ts';

const lan = { name: 'LAN', kind: 'lan', address: '192.168.10.1/24' };
const tether = { name: 'WAN', kind: 'wan', address: null, metric: 100 };
const wifi = { name: 'WIFI', kind: 'wan', address: null, metric: 600 };

test('which networks are a way out, and with what metric', () => {
  assert.equal(providesRoute(lan), false);
  assert.equal(providesRoute({ name: 'W', kind: 'wan', address: null }), true, 'asks for its address');
  assert.equal(providesRoute({ name: 'W', kind: 'wan', address: '203.0.113.2/24', gateway: '203.0.113.1' }), true);
  assert.equal(providesRoute({ name: 'W', kind: 'wan', address: '203.0.113.2/24', gateway: null }), false, 'a fixed address with no gateway leads nowhere');
  assert.equal(routeMetric({ name: 'W', kind: 'wan', address: null }), 1024);
  assert.equal(routeMetric({ name: 'W', kind: 'wan', address: '203.0.113.2/24', gateway: '203.0.113.1' }), 0);
  assert.equal(routeMetric(wifi), 600);
});

test('the order of upstream networks, from the configuration alone', () => {
  const ups = upstreams([wifi, lan, tether]);
  assert.deepEqual(ups.map(u => [u.name, u.rank, u.metric, u.tied, u.route, u.inUse]), [['WAN', 1, 100, false, null, false], ['WIFI', 2, 600, false, null, false]]);
  assert.equal(upstreamMark(ups[0], 2), '1st');
  assert.equal(upstreamMark(ups[1], 2), '2nd');
  assert.equal(upstreamCaption(ups[1], 2), 'metric 600');
  assert.equal(upstreamState(ups[1], 2), '', 'nothing is said about now without live data');
  // One upstream network needs no place in an order.
  const one = upstreams([lan, tether]);
  assert.equal(upstreamMark(one[0], 1), '');
  assert.equal(upstreamCaption(one[0], 1), 'metric 100', 'a metric that was asked for is shown');
  assert.equal(upstreamCaption(upstreams([lan, { name: 'WAN', kind: 'wan', address: null }])[0], 1), '', 'the system’s own, with nothing to compare it to, is not');
  assert.match(upstreamSentence(one[0], 1), /only upstream network/);
  // Left to the system, two that ask for their address end up the same.
  const tied = upstreams([{ name: 'A', kind: 'wan', address: null }, { name: 'B', kind: 'wan', address: null }]);
  assert.deepEqual(tied.map(u => [u.rank, u.metric, u.tied, u.given]), [[1, 1024, true, false], [1, 1024, true, false]]);
  assert.equal(upstreamMark(tied[0], 2), 'tied');
  assert.match(upstreamSentence(tied[1], 2), /left to chance/);
});

test('which one is carrying the traffic, from what the router reports', () => {
  const both = upstreams([tether, wifi, lan], [{ zone: 'WAN', defaultMetric: 100 }, { zone: 'WIFI', defaultMetric: 600 }, { zone: 'LAN' }]);
  assert.deepEqual(both.map(u => [u.name, u.route, u.inUse]), [['WAN', true, true], ['WIFI', true, false]]);
  assert.deepEqual(both.map(u => upstreamState(u, 2)), ['in use now', 'standing by']);
  assert.match(upstreamSentence(both[0], 2), /used 1st of 2 upstream networks .* carrying the traffic right now/);
  // The phone is not tethered: its route is gone and Wi-Fi has taken over.
  const fallen = upstreams([tether, wifi, lan], [{ zone: 'WAN' }, { zone: 'WIFI', defaultMetric: 600 }]);
  assert.deepEqual(fallen.map(u => [u.name, u.route, u.inUse]), [['WAN', false, false], ['WIFI', true, true]]);
  assert.deepEqual(fallen.map(u => upstreamState(u, 2)), ['no route now', 'in use now']);
  assert.equal(upstreamMark(fallen[0], 2), '1st', 'its place in the order is what was asked for, whatever is up');
  // The router's word decides what is in use, even where it differs from what was asked for.
  const swapped = upstreams([tether, wifi], [{ zone: 'WAN', defaultMetric: 2000 }, { zone: 'WIFI', defaultMetric: 600 }]);
  assert.deepEqual(swapped.map(u => u.inUse), [false, true]);
  // Nothing up at all.
  assert.ok(upstreams([tether, wifi], [{ zone: 'WAN' }, { zone: 'WIFI' }]).every(u => !u.inUse && u.route === false));
});

test('ordinals and the metric field', () => {
  assert.deepEqual([1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 101, 111].map(ordinal), ['1st', '2nd', '3rd', '4th', '11th', '12th', '13th', '21st', '22nd', '23rd', '101st', '111th']);
  assert.deepEqual(parseMetric(''), { metric: null });
  assert.deepEqual(parseMetric('  '), { metric: null });
  assert.deepEqual(parseMetric(' 100 '), { metric: 100 });
  assert.deepEqual(parseMetric('65535'), { metric: 65535 });
  for (const bad of ['0', '65536', '-1', '1.5', 'low', '1e3']) assert.ok('problem' in parseMetric(bad), bad);
});

test('rules that let traffic out are offered again for a new upstream network', () => {
  let n = 0;
  const id = () => `new-${++n}`;
  const rule = (over) => ({ id: 'r', name: 'LAN internet access', source: 'LAN', destination: 'WAN', protocol: 'Any', port: 'Any', action: 'Allow', enabled: true, ...over });
  const cfg = { networks: [tether, wifi, lan, { name: 'Guest', kind: 'lan' }], rules: [
    rule({ id: 'a' }),
    rule({ id: 'b', name: 'Guest web', source: 'Guest', protocol: 'TCP', port: '443' }),
    rule({ id: 'c', name: 'Block telemetry', action: 'Block', destinationAddress: '198.51.100.7' }),
    rule({ id: 'd', name: 'Publish web', source: 'WAN', destination: 'LAN', nat: { port: 443 } }),
    rule({ id: 'e', name: 'To a host out there', destinationHost: 'remote-admin' }),
    rule({ id: 'f', name: 'LAN to Guest', destination: 'Guest' }),
    rule({ id: 'g', name: 'Anything anywhere', destination: 'Any' }),
  ] };
  const copies = rulesForNewUpstream(cfg, 'WIFI', id);
  assert.deepEqual(copies.map(r => [r.name, r.source, r.destination, r.action]), [
    ['LAN internet access (WIFI)', 'LAN', 'WIFI', 'Allow'],
    ['Guest web (WIFI)', 'Guest', 'WIFI', 'Allow'],
    ['Block telemetry (WIFI)', 'LAN', 'WIFI', 'Block'],
  ], 'what goes out through WAN, blocks included; nothing that comes in, names a machine there, or covers every network already');
  assert.deepEqual(copies.map(r => r.id), ['new-1', 'new-2', 'new-3']);
  assert.equal(copies[1].port, '443');
  assert.equal(copies[2].destinationAddress, '198.51.100.7');
  // Offered once: with the copies in place there is nothing left to offer.
  assert.deepEqual(rulesForNewUpstream({ ...cfg, rules: [...cfg.rules, ...copies] }, 'WIFI', id), []);
  // The only upstream network has nothing to copy from.
  assert.deepEqual(rulesForNewUpstream({ networks: [tether, lan], rules: cfg.rules }, 'WAN', id), []);
});
