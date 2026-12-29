import test from 'node:test';
import assert from 'node:assert/strict';
import { barAt, bars, countryName, destination, filterLabels, fullness, lasted, machineName, NO_FILTERS, protocolName, question, roundAbove, serviceName, share, shouldAskAgain, SPANS, stepLabel } from '../src/traffic.ts';

test('the question carries the span and only the filters that are set', () => {
  assert.equal(question(3600, NO_FILTERS, 10_000.7), 'from=6400&limit=200');
  assert.equal(question(86_400, { ...NO_FILTERS, device: 'aa:bb:cc:00:11:22', country: 'CN', site: ' camera ' }, 100_000, 50), 'from=13600&limit=50&device=aa%3Abb%3Acc%3A00%3A11%3A22&country=CN&site=camera');
  assert.equal(question(86_400, NO_FILTERS, 100), 'from=0&limit=200', 'never before the beginning of time');
  assert.deepEqual(SPANS.map(s => s.secs), [3600, 86_400, 604_800, 2_592_000]);
});

test('countries, services and machines are called what people call them', () => {
  assert.deepEqual(['DE', 'cn', 'US'].map(c => countryName(c)), ['Germany', 'China', 'United States']);
  assert.deepEqual([countryName(''), countryName(null)], ['Not known', 'Not known']);
  assert.equal(countryName('XX', { of: () => undefined }), 'XX', 'a code nobody knows is shown as it is');
  assert.deepEqual([[443, 6], [443, 17], [53, 17], [123, 17], [22, 6], [8883, 6], [51820, 17], [6881, 6], [500, 17], [40123, 6], [40123, 17], [0, 1], [0, 47]].map(([p, n]) => serviceName(p, n)),
    ['Web', 'Web (QUIC)', 'DNS', 'Time (NTP)', 'Remote login (SSH)', 'Device messages (MQTT)', 'VPN (WireGuard)', 'BitTorrent', 'VPN (IPsec)', 'TCP 40123', 'UDP 40123', 'Ping', 'GRE']);
  assert.deepEqual([6, 17, 99].map(protocolName), ['TCP', 'UDP', 'protocol 99']);
  assert.deepEqual([destination({ name: 'www.example.com', remote: '203.0.113.9' }), destination({ name: null, remote: '203.0.113.9' })], ['www.example.com', '203.0.113.9']);
  const devices = [{ mac: 'aa:bb:cc:00:00:30', name: 'laptop', address: '192.168.10.30' }, { mac: 'aa:bb:cc:00:00:40', name: null, address: '192.168.20.40' }];
  assert.deepEqual(machineName('aa:bb:cc:00:00:30', devices), { name: 'laptop', detail: '192.168.10.30' });
  // No name: its address, with the hardware address beside it. Known only by address: found that way too.
  assert.deepEqual(machineName('aa:bb:cc:00:00:40', devices), { name: '192.168.20.40', detail: 'aa:bb:cc:00:00:40' });
  assert.deepEqual(machineName('192.168.10.30', devices), { name: 'laptop', detail: '192.168.10.30' });
  assert.deepEqual(machineName('192.168.10.99', devices), { name: '192.168.10.99', detail: '' });
});

test('the filters that are set are listed so that each can be taken off', () => {
  assert.deepEqual(filterLabels(NO_FILTERS, [], []), []);
  const labels = filterLabels({ device: 'aa:bb:cc:00:00:30', network: 'IoT', country: 'CN', site: 'camera', owner: '64504', dir: 'out' }, [{ mac: 'aa:bb:cc:00:00:30', name: 'laptop', address: null }], [{ key: '64504', label: 'Shenzhen Cloud Co., Ltd.', connections: 1, bytesOut: 1, bytesIn: 1 }]);
  assert.deepEqual(labels.map(l => l.label), ['Machine: laptop', 'Network: IoT', 'Country: China', 'Site: camera', 'Company: Shenzhen Cloud Co., Ltd.', 'Outgoing']);
  assert.deepEqual(labels.map(l => l.key), ['device', 'network', 'country', 'site', 'owner', 'dir']);
  assert.equal(filterLabels({ ...NO_FILTERS, owner: '64999' }, [], [])[0].label, 'Company: network 64999');
});

test('lengths of time and moments read naturally', () => {
  assert.deepEqual([0, 8, 59, 60, 240, 3600, 7500, 86_400, 3 * 86_400].map(lasted), ['0 s', '8 s', '59 s', '1 min', '4 min', '1 h', '2 h 5 min', '1 day', '3 days']);
  // 2026-12-29 12:00:00 UTC.
  const noon = 1_798_545_600;
  const utc = { timeZone: 'UTC' };
  assert.equal(new Date(noon * 1000).toLocaleTimeString('en-GB', { ...utc, hour: '2-digit', minute: '2-digit' }), '12:00');
  assert.match(stepLabel(noon, 60, 'en-GB'), /^\d\d:\d\d$/);
  assert.match(stepLabel(noon, 7200, 'en-GB'), /^\d+ Dec, \d\d:\d\d$/);
  assert.match(stepLabel(noon, 86_400, 'en-GB'), /^\d+ Dec$/);
});

test('the graph over time stands on its baseline and fits its box', () => {
  const step = (time, bytesOut, bytesIn) => ({ time, connections: 1, bytesOut, bytesIn });
  const { bars: drawn, top } = bars([step(0, 0, 0), step(60, 100, 924), step(120, 1, 0), step(180, 0, 3 * 1024 * 1024)], 400, 100);
  assert.equal(top, 5 * 1024 * 1024, 'the top is a round figure above the highest step');
  assert.deepEqual(drawn.map(b => Math.round(b.x)), [1, 101, 201, 301]);
  assert.ok(drawn.every(b => b.w === 98 && b.y + b.h === 100), 'every bar ends on the baseline, with a gap to the next');
  // Nothing is nothing; next to nothing is still a hairline; the highest is as tall as its share of the top.
  assert.deepEqual([drawn[0].h, drawn[2].h, drawn[3].h], [0, 1, 60]);
  assert.deepEqual([barAt(drawn, 0, 400).bucket.time, barAt(drawn, 250, 400).bucket.time, barAt(drawn, 400, 400).bucket.time, barAt(drawn, -5, 400).bucket.time], [0, 120, 180, 0]);
  assert.equal(barAt([], 10, 400), null);
  assert.deepEqual(bars([], 400, 100), { bars: [], top: 1 });
  assert.deepEqual([0, 1, 3, 700, 1024, 1500, 600 * 1024, 300 * 1024 ** 3].map(roundAbove), [1, 1, 5, 1024, 1024, 2048, 1024 * 1024, 500 * 1024 ** 3]);
});

test('a row is as wide as its share of the most', () => {
  const row = (bytesOut, bytesIn) => ({ key: 'k', label: null, connections: 1, bytesOut, bytesIn });
  const rows = [row(600, 400), row(100, 150), row(0, 1), row(0, 0)];
  assert.deepEqual(rows.map(r => share(r, rows)), [100, 25, 1, 1]);
  assert.equal(share(row(0, 0), [row(0, 0)]), 0);
});

test('the view is asked for again when something new was recorded, but not in a hurry', () => {
  const seen = { newest: 1000, open: 3, asked: 500 };
  assert.equal(shouldAskAgain({ newest: 1000, open: 3 }, seen, 600), false, 'nothing new');
  assert.equal(shouldAskAgain({ newest: 1010, open: 3 }, seen, 600), true);
  assert.equal(shouldAskAgain({ newest: 1000, open: 4 }, seen, 600), true);
  assert.equal(shouldAskAgain({ newest: 1010, open: 3 }, seen, 505), false, 'asked five seconds ago');
  assert.equal(shouldAskAgain(null, seen, 600), false);
  assert.deepEqual([fullness({ connections: 0, roomFor: 1000 }), fullness({ connections: 256, roomFor: 1000 }), fullness({ connections: 2000, roomFor: 1000 }), fullness({ connections: 5, roomFor: 0 })], [0, 26, 100, 0]);
});
