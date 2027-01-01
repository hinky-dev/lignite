import test from 'node:test';
import assert from 'node:assert/strict';
import { interfaceProblem, interfacesText, parseInterfaces } from '../src/management.ts';

test('what is typed becomes a list of interface names', () => {
  assert.deepEqual(parseInterfaces('wlan0'), ['wlan0']);
  assert.deepEqual(parseInterfaces(' wlan0,  wlp3s0 ;usb0\n'), ['wlan0', 'wlp3s0', 'usb0']);
  assert.deepEqual(parseInterfaces('wlan0, wlan0'), ['wlan0'], 'each name once');
  assert.deepEqual(parseInterfaces(''), []);
  assert.deepEqual(parseInterfaces(' , '), []);
  // Nothing that could not be an interface name gets through, and none is longer than the kernel allows.
  assert.deepEqual(parseInterfaces('wlan0"; drop'), ['wlan0', 'drop']);
  assert.deepEqual(parseInterfaces('eth0.10 br-lan_1'), ['eth0.10', 'br-lan_1']);
  assert.equal(parseInterfaces('a'.repeat(40))[0].length, 15);
  assert.equal(interfacesText(['wlan0', 'usb0']), 'wlan0, usb0');
  assert.equal(interfacesText(undefined), '');
  assert.deepEqual(parseInterfaces(interfacesText(['wlan0', 'usb0'])), ['wlan0', 'usb0'], 'what is shown reads back the same');
});

test('an interface that is already a network is pointed to its own switch', () => {
  const networks = [
    { name: 'WAN', interface: 'eno1' },
    { name: 'LAN', interface: 'eno2' },
    { name: 'IoT', interface: 'eno2', vlan: 30 },
  ];
  assert.equal(interfaceProblem('wlan0', networks), null);
  assert.match(interfaceProblem('eno2', networks), /carries the network LAN/);
  assert.match(interfaceProblem('eno2.30', networks), /carries the network IoT/);
  assert.match(interfaceProblem('wg0', networks, [{ interface: 'wg0' }]), /VPN tunnel/);
  assert.match(interfaceProblem('lo', networks), /always let in/);
});
