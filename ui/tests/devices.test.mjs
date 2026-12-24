import test from 'node:test';
import assert from 'node:assert/strict';
import { addressFrom, ago, deviceStatus, normaliseMac } from '../src/devices.ts';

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

test('hardware addresses as people paste them', () => {
  assert.equal(normaliseMac(' AA-BB-CC-DD-EE-0F '), 'aa:bb:cc:dd:ee:0f');
  assert.equal(normaliseMac('aabbccddee0f'), 'aa:bb:cc:dd:ee:0f');
  assert.equal(normaliseMac('aa:bb:cc:dd:ee:0f'), 'aa:bb:cc:dd:ee:0f');
  for (const bad of ['ff:ff:ff:ff:ff:ff', '01:00:5e:00:00:01', '00:00:00:00:00:00', 'aa:bb:cc:dd:ee', 'aa:bb:cc:dd:ee:0g', '']) assert.equal(normaliseMac(bad), null, bad);
});
