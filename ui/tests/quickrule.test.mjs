import { test } from 'node:test';
import assert from 'node:assert/strict';
import { addressEnd, addressFamily, addressesMeet, buildRule, concerns, includes, listName, localRanges, nameChoices, otherEnds, overlaps, place, ruleName, serviceOf, siteOf, within, zoneEnd, zoneOf } from '../src/quickrule.ts';

const zones = [{ name: 'WAN', kind: 'wan' }, { name: 'LAN', kind: 'lan' }, { name: 'IoT', kind: 'lan' }, { name: 'Roaming', kind: 'vpn' }];
const cfg = {
  networks: [{ name: 'WAN', kind: 'wan', address: null }, { name: 'LAN', kind: 'lan', address: '192.168.10.1/24' }, { name: 'IoT', kind: 'lan', address: '192.168.30.1/24' }],
  vpn: { wireguard: [{ name: 'Roaming', address: '10.8.0.1/24' }] },
};
const live = [{ zone: 'WAN', kind: 'wan', addresses6: ['2600:1700:291:3530::49/128'] }, { zone: 'LAN', kind: 'lan', addresses6: ['2600:1700:291:353f::1/64'] }];
const tv = { id: 'tv', name: 'Living room TV', address: '192.168.10.102', zone: 'LAN', mac: 'aa:bb:cc:00:11:22', position: [0, 0, 0] };
const phone = { id: 'device:de:ad:be:ef:00:01', name: 'Phone', address: '192.168.10.55', zone: 'LAN', mac: 'de:ad:be:ef:00:01', position: [0, 0, 0] };
const known = { zones, hosts: [tv], candidates: [phone], ranges: localRanges(cfg, live) };
const rule = (over = {}) => ({ id: 'r', name: 'r', source: 'LAN', destination: 'WAN', protocol: 'Any', port: 'Any', action: 'Allow', enabled: true, ...over });

test('addresses of both families are told apart, and nothing else passes for one', () => {
  for (const good of ['192.0.2.1', '192.0.2.0/24', '0.0.0.0/0']) assert.equal(addressFamily(good), 4, good);
  for (const good of ['2001:db8::1', '2001:db8::/32', '::', '::1', '2001:0db8:0000:0000:0000:0000:0000:0001', '::ffff:192.0.2.1', '1:2:3:4:5:6:7::']) assert.equal(addressFamily(good), 6, good);
  for (const bad of ['', null, undefined, 'example.com', '192.0.2', '192.0.2.256', '01.2.3.4', '192.0.2.1/33', '192.0.2.1/', '2001:db8::1/129', '2001:db8:::1', '1:2:3:4:5:6:7:8:9', '1:2:3:4:5:6:7', 'fe80::1%eth0', '2001:db8::g', '?', '192.0.2.1:443'])
    assert.equal(addressFamily(bad), null, String(bad));
});

test('one range inside another, and two that meet', () => {
  assert.ok(within('192.168.10.102', '192.168.10.0/24') && within('192.168.10.0/25', '192.168.10.0/24') && within('10.1.2.3', '0.0.0.0/0'));
  assert.ok(!within('192.168.10.0/24', '192.168.10.102') && !within('192.168.11.1', '192.168.10.0/24'));
  assert.ok(within('2600:1700:291:353f:1234::9', '2600:1700:291:353f::/64') && !within('2600:1700:291:3530::49', '2600:1700:291:353f::/64'));
  assert.ok(!within('192.168.10.1', '::/0'), 'an IPv4 address is in no IPv6 range');
  assert.ok(addressesMeet('192.168.10.0/24', '192.168.10.9') && addressesMeet('192.168.10.9', '192.168.10.0/24') && !addressesMeet('192.168.10.9', '192.168.10.10'));
});

test('an address is on the network whose range holds it, the provider’s IPv6 block included', () => {
  assert.deepEqual(known.ranges, [{ zone: 'LAN', net: '192.168.10.0/24' }, { zone: 'IoT', net: '192.168.30.0/24' }, { zone: 'Roaming', net: '10.8.0.0/24' }, { zone: 'LAN', net: '2600:1700:291:353f:0:0:0:0/64' }]);
  assert.equal(zoneOf('192.168.30.7', known.ranges), 'IoT');
  assert.equal(zoneOf('10.8.0.4', known.ranges), 'Roaming');
  assert.equal(zoneOf('2600:1700:291:353f:a1b2::7', known.ranges), 'LAN');
  assert.equal(zoneOf('142.250.72.14', known.ranges), null);
  assert.equal(zoneOf('2607:f8b0:4005:80a::200e', known.ranges), null);
});

test('the side that is one address: a host, a machine that becomes one, or the bare address', () => {
  assert.deepEqual(addressEnd('192.168.10.102', null, known), { id: 'address', label: 'Living room TV (192.168.10.102)', zone: 'LAN', address: '192.168.10.102', host: 'tv' });
  assert.equal(addressEnd('192.168.10.55', null, known).host, 'device:de:ad:be:ef:00:01');
  assert.deepEqual(addressEnd('142.250.72.14', 'www.google.com', known), { id: 'address', label: '142.250.72.14 (www.google.com)', zone: 'WAN', address: '142.250.72.14' });
  assert.deepEqual(addressEnd('192.168.30.9', null, known), { id: 'address', label: '192.168.30.9', zone: 'IoT', address: '192.168.30.9' });
});

test('who can be on the other side', () => {
  const remote = addressEnd('142.250.72.14', 'www.google.com', known);
  // Seen from the TV: the TV first, then its network, the other local ones, and all of them. Never the internet to the internet.
  assert.deepEqual(otherEnds(remote, { address: '192.168.10.102', name: 'Living room TV' }, known).map(e => e.id), ['peer', 'zone:LAN', 'zone:IoT', 'zone:Roaming', 'zone:Any']);
  assert.equal(otherEnds(remote, { address: '192.168.10.102' }, known)[0].host, 'tv');
  // With nobody on the other side, the local networks and all of them.
  assert.deepEqual(otherEnds(remote, null, known).map(e => e.id), ['zone:LAN', 'zone:IoT', 'zone:Roaming', 'zone:Any']);
  // An IPv6 address cannot share a rule with a machine known by its IPv4 address; its network leads instead.
  const six = addressEnd('2607:f8b0:4005:80a::200e', null, known);
  assert.deepEqual(otherEnds(six, { address: '192.168.30.7' }, known).map(e => e.id), ['zone:IoT', 'zone:LAN', 'zone:Roaming', 'zone:Any']);
  // For a local machine the internet comes first, and its own network is left out.
  const local = addressEnd('192.168.10.102', null, known);
  assert.deepEqual(otherEnds(local, null, known).map(e => e.id), ['zone:WAN', 'zone:IoT', 'zone:Roaming', 'zone:Any']);
  assert.deepEqual(otherEnds(local, { address: '203.0.113.9' }, known).map(e => e.id), ['peer', 'zone:WAN', 'zone:IoT', 'zone:Roaming', 'zone:Any']);
  assert.equal(otherEnds(local, { address: '192.168.10.102' }, known)[0].id, 'zone:WAN', 'a machine is not its own other side');
});

test('the rule a choice describes', () => {
  const remote = addressEnd('142.250.72.14', 'www.google.com', known);
  const [tvEnd, lan] = otherEnds(remote, { address: '192.168.10.102' }, known);
  const out = buildRule(remote, { action: 'Block', direction: 'to', other: tvEnd, service: null }, 'a');
  assert.deepEqual(out, { id: 'a', name: 'Block Living room TV (192.168.10.102) → 142.250.72.14 (www.google.com)', source: 'LAN', destination: 'WAN', protocol: 'Any', port: 'Any', action: 'Block', enabled: true, log: false, sourceAddress: '192.168.10.102', destinationAddress: '142.250.72.14', sourceHost: 'tv' });
  const web = buildRule(remote, { action: 'Block', direction: 'to', other: lan, service: { protocol: 'TCP', port: 443 }, name: '  No Google for anyone ' }, 'b');
  assert.deepEqual([web.name, web.source, web.sourceAddress, web.protocol, web.port], ['No Google for anyone', 'LAN', undefined, 'TCP', '443']);
  // The other way round: the address starts the connections.
  const inbound = buildRule(remote, { action: 'Block', direction: 'from', other: zoneEnd('Any'), service: { protocol: 'ICMP' } }, 'c');
  assert.deepEqual([inbound.source, inbound.sourceAddress, inbound.destination, inbound.protocol, inbound.port], ['WAN', '142.250.72.14', 'Any', 'ICMP', 'Any']);
  assert.equal(ruleName(remote, { action: 'Allow', direction: 'to', other: lan, service: { protocol: 'UDP', port: 443 } }), 'Allow Everything on LAN → 142.250.72.14 (www.google.com), UDP 443');
  assert.ok(ruleName(addressEnd('2001:db8::1', 'x'.repeat(200), known), { action: 'Block', direction: 'to', other: lan, service: null }).length <= 100);
});

test('what stands in the way of a rule, and what is worth a word', () => {
  assert.match(concerns(rule({ sourceAddress: '192.168.10.102', destinationAddress: '2001:db8::1' }), zones).problem, /IPv4 address and the other an IPv6 one/);
  assert.equal(concerns(rule({ sourceAddress: '192.168.10.102', destinationAddress: '203.0.113.9' }), zones).problem, '');
  assert.match(concerns(rule({ source: 'LAN', destination: 'LAN' }), zones).notes[0], /reach each other directly/);
  assert.deepEqual(concerns(rule({ source: 'Any', destination: 'Any' }), zones).notes, []);
});

test('two rules that could decide the same connection', () => {
  const all = rule();
  assert.ok(overlaps(all, rule({ destinationAddress: '203.0.113.9', protocol: 'TCP', port: '443' })));
  assert.ok(overlaps(rule({ protocol: 'TCP', port: '400-500' }), rule({ protocol: 'TCP', port: '443' })));
  assert.ok(!overlaps(rule({ protocol: 'TCP', port: '80' }), rule({ protocol: 'TCP', port: '443' })));
  assert.ok(!overlaps(rule({ protocol: 'UDP' }), rule({ protocol: 'TCP' })));
  assert.ok(!overlaps(rule({ source: 'IoT' }), rule({ source: 'LAN' })) && overlaps(rule({ source: 'Any' }), rule({ source: 'LAN' })));
  assert.ok(!overlaps(rule({ destinationAddress: '203.0.113.9' }), rule({ destinationAddress: '203.0.113.10' })));
  assert.ok(overlaps(rule({ destinationAddress: '203.0.113.0/24' }), rule({ destinationAddress: '203.0.113.10' })));
  assert.ok(!overlaps(rule({ destinationAddress: '2001:db8::1' }), rule({ destinationAddress: '203.0.113.10' })), 'one family never meets the other');
  assert.ok(includes(all, rule({ sourceAddress: '192.168.10.102', protocol: 'TCP', port: '443' })));
  assert.ok(!includes(rule({ protocol: 'TCP', port: '443' }), all) && !includes(rule({ sourceAddress: '192.168.10.102' }), all));
  assert.ok(includes(rule({ destinationAddress: '203.0.113.0/24' }), rule({ destinationAddress: '203.0.113.10' })));
});

test('a new rule goes in front of the first rule that would decide its connections the other way', () => {
  const rules = [
    rule({ id: 'dns', name: 'IoT DNS', source: 'IoT', protocol: 'UDP', port: '53' }),
    rule({ id: 'out', name: 'Trusted internet access' }),
    rule({ id: 'guest', name: 'Isolate', source: 'IoT', destination: 'LAN', action: 'Block' }),
  ];
  const block = rule({ id: 'n', action: 'Block', sourceAddress: '192.168.10.102', destinationAddress: '142.250.72.14' });
  assert.deepEqual(place(rules, block), { index: 1, before: rules[1] });
  // A rule that is switched off decides nothing.
  assert.deepEqual(place([{ ...rules[1], enabled: false }], block), { index: 1 });
  // Nothing lets it through: it goes at the end.
  assert.deepEqual(place([rules[0], rules[2]], block), { index: 2 });
  // Already blocked by a wider rule: there is nothing to add.
  const wide = rule({ id: 'w', name: 'No Google', action: 'Block', destinationAddress: '142.250.0.0/15' });
  assert.deepEqual(place([wide, rules[1]], block), { index: 0, already: wide });
  // A narrower rule of the same kind does not make it unnecessary; the allow behind it still decides the rest.
  const narrow = rule({ id: 'x', action: 'Block', sourceAddress: '192.168.10.102', destinationAddress: '142.250.72.14', protocol: 'TCP', port: '443' });
  assert.deepEqual(place([narrow, rules[1]], block), { index: 1, before: rules[1] });
  // An allow goes in front of the block that would stop it.
  const allow = rule({ id: 'a', source: 'IoT', destination: 'LAN', destinationAddress: '192.168.10.20', protocol: 'TCP', port: '445' });
  assert.deepEqual(place(rules, allow), { index: 2, before: rules[2] });
});

test('names: the site, the one name, and the lists they go on', () => {
  assert.deepEqual(nameChoices({ name: 'Ads.Example.com.', site: 'example.com' }), ['example.com', 'ads.example.com']);
  assert.deepEqual(nameChoices({ name: 'example.com', site: 'example.com' }), ['example.com']);
  assert.equal(nameChoices({ name: '192.168.10.9', site: null }).length + nameChoices({ name: 'printer', site: '' }).length + nameChoices({ name: 'bad name.com' }).length, 0, 'an address, a bare word and a phrase are not names to block');
  assert.equal(siteOf('cdn.assets.example.com'), 'example.com');
  assert.equal(siteOf('www.bbc.co.uk'), 'bbc.co.uk');
  assert.equal(siteOf('example.com'), 'example.com');
  const blocking = { enabled: true, allow: ['ok.example.com', 'Ads.Tracker.net'], deny: ['x.tracker.net', 'other.org'] };
  // Blocking a site takes it off the allow list and replaces narrower blocks.
  assert.deepEqual(listName(blocking, 'tracker.net', 'deny'), { allow: ['ok.example.com', 'Ads.Tracker.net'], deny: ['other.org', 'tracker.net'], already: null });
  assert.deepEqual(listName(blocking, 'ads.tracker.net', 'deny'), { allow: ['ok.example.com'], deny: ['x.tracker.net', 'other.org', 'ads.tracker.net'], already: null });
  assert.equal(listName(blocking, 'deep.other.org', 'deny').already, 'other.org');
  assert.deepEqual(listName(blocking, 'other.org', 'allow'), { allow: ['ok.example.com', 'Ads.Tracker.net', 'other.org'], deny: ['x.tracker.net'], already: null });
});

test('what a protocol in words is to a rule', () => {
  assert.deepEqual(serviceOf('TCP', 443), { protocol: 'TCP', port: 443 });
  assert.deepEqual(serviceOf(17, 53), { protocol: 'UDP', port: 53 });
  assert.deepEqual(serviceOf('icmp'), { protocol: 'ICMP' });
  assert.deepEqual(serviceOf('IPv6-ICMP', 0), { protocol: 'ICMP' });
  assert.equal(serviceOf('GRE', 0), null);
  assert.equal(serviceOf(null), null);
});
