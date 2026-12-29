import test from 'node:test';
import assert from 'node:assert/strict';
import { addressFrom, ago, deviceStatus, nextSort, sortDevices } from '../src/devices.ts';
import { portsNote, webLink } from '../src/devices.ts';

const device = (over = {}) => ({ online: false, lastSeen: null, addressing: 'static', leaseExpires: null, ...over });

test('time since a machine was last seen', () => {
  assert.equal(ago(5), 'moments ago');
  assert.equal(ago(600), '10 min ago');
  assert.equal(ago(3 * 3600 + 50), '3 h ago');
  assert.equal(ago(5 * 86400), '5 days ago');
});

test('status of a machine', () => {
  const now = 1_000_000;
  assert.deepEqual(deviceStatus(device({ online: true }), now, false), { text: 'Online', tone: 'up' });
  assert.equal(deviceStatus(device({ lastSeen: now - 7200 }), now, true).text, 'Offline · seen 2 h ago');
  assert.equal(deviceStatus(device(), now, true).text, 'Offline · never seen');
  // Until the router has asked, "not known to be online" is not yet "offline".
  assert.deepEqual(deviceStatus(device({ lastSeen: now - 7200 }), now, false), { text: 'Checking…', tone: 'pending' });
  // A wake signal was just sent: say so for two minutes, then go back to the facts.
  assert.equal(deviceStatus(device({ lastSeen: now - 7200 }), now, true, now - 30).text, 'Wake sent · waiting');
  assert.equal(deviceStatus(device({ lastSeen: now - 7200 }), now, true, now - 300).text, 'Offline · seen 2 h ago');
  assert.equal(deviceStatus(device({ online: true }), now, true, now - 30).text, 'Online');
});

test('where an address comes from', () => {
  assert.equal(addressFrom(device({ addressing: 'reserved' })), 'Reserved');
  assert.equal(addressFrom(device({ addressing: 'dhcp', leaseExpires: 5 })), 'DHCP');
  assert.equal(addressFrom(device({ addressing: 'dhcp' })), 'DHCP · lease ended');
  assert.equal(addressFrom(device()), 'Set on the device');
});

const list = [
  { mac: 'aa:00:00:00:00:01', name: 'nas', address: '192.168.11.10', zone: 'LAN', online: true, lastSeen: 900 },
  { mac: 'aa:00:00:00:00:02', name: null, address: '192.168.20.5', zone: 'Guest', online: false, lastSeen: 500 },
  { mac: 'aa:00:00:00:00:03', name: 'Build-2', address: '192.168.11.9', zone: 'LAN', online: false, lastSeen: 800 },
  { mac: 'aa:00:00:00:00:04', name: 'printer', address: null, zone: null, online: false, lastSeen: null },
  { mac: 'aa:00:00:00:00:05', name: 'build-10', address: '192.168.11.100', zone: 'LAN', online: true, lastSeen: 950 },
].map(d => device(d));
const order = (sort) => sortDevices(list, sort).map(d => d.mac.slice(-1)).join('');

test('sorting by network groups each network, in address order', () => {
  assert.equal(order({ key: 'network', descending: false }), '23154');
  assert.equal(order({ key: 'network', descending: true }), '31524');
});

test('sorting by the other columns', () => {
  assert.equal(order(null), '12345', 'no sort keeps the order the router gave');
  assert.equal(order({ key: 'name', descending: false }), '35142', 'Build-2 before build-10; the unnamed one last');
  assert.equal(order({ key: 'name', descending: true }), '41532');
  assert.equal(order({ key: 'address', descending: false }), '31524');
  assert.equal(order({ key: 'address', descending: true }), '25134', 'no address stays last');
  assert.equal(order({ key: 'status', descending: false }), '51324', 'online first, then most recently seen');
  assert.deepEqual(sortDevices(list, { key: 'name', descending: false }).length, list.length);
  assert.equal(order(null), '12345', 'the list itself is not reordered');
});

test('a column header cycles ascending, descending, off', () => {
  const up = nextSort(null, 'network');
  assert.deepEqual(up, { key: 'network', descending: false });
  assert.deepEqual(nextSort(up, 'network'), { key: 'network', descending: true });
  assert.equal(nextSort(nextSort(up, 'network'), 'network'), null);
  assert.deepEqual(nextSort(up, 'name'), { key: 'name', descending: false });
});

test('an open web port becomes a link to the device, and nothing else can', () => {
  assert.deepEqual(webLink('192.168.11.20', 80), { href: 'http://192.168.11.20/', label: '80', secure: false });
  assert.deepEqual(webLink('192.168.11.20', 443), { href: 'https://192.168.11.20/', label: '443', secure: true });
  assert.equal(webLink('192.168.11.20', 8080).href, 'http://192.168.11.20:8080/');
  assert.equal(webLink('192.168.11.20', 8443).href, 'https://192.168.11.20:8443/');
  assert.equal(webLink('192.168.11.20', 5001).href, 'https://192.168.11.20:5001/');
  for (const bad of [null, '', 'example.com', '192.168.11.20/path', '192.168.11.20@evil.example', '192.168.11', '192.168.11.256', 'javascript:alert(1)', '1.2.3.4:80'])
    assert.equal(webLink(bad, 80), null, String(bad));
  for (const port of [0, -1, 70000, 80.5, NaN]) assert.equal(webLink('192.168.11.20', port), null, String(port));
});

test('the web pages column says why it is empty', () => {
  assert.equal(portsNote({ online: true, ports: null }), 'Not looked at');
  assert.equal(portsNote({ online: false, ports: null }), '—');
  assert.equal(portsNote({ online: true, ports: [] }), 'None found');
  assert.equal(portsNote({ online: true, ports: [80] }), '');
});

import { KIND_NAMES, kindBasis, kindName, kindNote } from '../src/devices.ts';

test('a kind is named, and says what it rests on', () => {
  assert.equal(kindName('tv'), 'TV or streaming box');
  assert.equal(kindName(null), 'Not known');
  assert.equal(kindName('toaster'), 'toaster', 'a kind from a newer router is shown as it came');
  assert.deepEqual(Object.keys(KIND_NAMES), ['phone', 'tablet', 'computer', 'tv', 'speaker', 'printer', 'console', 'storage', 'camera', 'network', 'iot', 'other']);
  assert.equal(kindBasis('label'), 'You said so');
  assert.ok(kindBasis('name').startsWith('A guess') && kindBasis('vendor').startsWith('A guess'), 'the weak grounds are called guesses');
  assert.equal(kindBasis(null), '');
  assert.equal(kindNote({ kind: 'printer', kindFrom: 'announcement', detail: 'HP OfficeJet Pro 9010' }), 'HP OfficeJet Pro 9010 · It announces itself');
  assert.equal(kindNote({ kind: 'storage', kindFrom: 'name', detail: null }), 'A guess from its name');
  // A system or model can be known when the kind is not.
  assert.equal(kindNote({ kind: null, kindFrom: null, detail: 'Linux' }), 'Linux');
  assert.equal(kindNote({ kind: null, kindFrom: null, detail: null }), '');
});
