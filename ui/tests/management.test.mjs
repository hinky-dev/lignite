import test from 'node:test';
import assert from 'node:assert/strict';
import { handOver, handOverDone, handOverNote, interfaceProblem, interfacesText, parseInterfaces } from '../src/management.ts';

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
  assert.match(interfaceProblem('eno2', networks), /is the interface of the network LAN/);
  assert.match(interfaceProblem('eno2.30', networks), /is the interface of the network IoT/);
  assert.match(interfaceProblem('wg0', networks, [{ interface: 'wg0' }]), /VPN tunnel/);
  assert.match(interfaceProblem('lo', networks), /always let in/);
});

test('an interface on the list that becomes a network hands its access over to that network', () => {
  // The network's interface leaves the list; the others stay.
  assert.deepEqual(handOver(['wlan0', 'usb0'], ['wlan0']), { moved: ['wlan0'], rest: ['usb0'] });
  assert.deepEqual(handOver(['wlan0'], [' wlan0 ', 'wlan0.30']), { moved: ['wlan0'], rest: [] });
  // A VLAN's own name counts as well as the port it is on.
  assert.deepEqual(handOver(['eno2.30', 'wlan0'], ['eno2', 'eno2.30']), { moved: ['eno2.30'], rest: ['wlan0'] });
  // Nothing to do when the network's interface was never listed, or nothing is.
  assert.deepEqual(handOver(['wlan0'], ['eno2']), { moved: [], rest: ['wlan0'] });
  assert.deepEqual(handOver(undefined, ['wlan0']), { moved: [], rest: [] });
  assert.deepEqual(handOver(['wlan0'], ['', '  ']), { moved: [], rest: ['wlan0'] });

  // The editor says what saving does, and what it costs with the network's own switch off.
  assert.equal(handOverNote([], true), '');
  assert.match(handOverNote(['wlan0'], true), /^wlan0 is let in .* saving takes it off it\. The box above takes over/);
  assert.match(handOverNote(['wlan0'], false), /can no longer be reached through wlan0\.$/);
  assert.match(handOverNote(['eno2', 'eno2.30'], true), /^eno2 and eno2\.30 are let in .* takes them off it/);
  assert.equal(handOverDone([], 'WLAN', true), '');
  assert.match(handOverDone(['wlan0'], 'WLAN', true), /WLAN now lets SSH and the console in itself/);
  assert.match(handOverDone(['wlan0'], 'WLAN', false), /WLAN does not let SSH or the console in/);
});
