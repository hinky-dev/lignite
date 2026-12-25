import test from 'node:test';
import assert from 'node:assert/strict';
import { addressFrom, ago, deviceStatus, nextSort, sortDevices } from '../src/devices.ts';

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
