import test from 'node:test';
import assert from 'node:assert/strict';
import { behindAll, CASE, faceRoom, layoutSockets, panelName, socketViews, speedWords, spot, tally, usbName, usbStandard } from '../src/ports.ts';

const device = (path, name, speedMbps, kind, extra = {}) => ({ path, name, vendor: null, speedMbps, kind, interfaces: [], behind: [], fasterElsewhere: false, ...extra });
const usb = (n, maxMbps, extra = {}) => ({ id: `usb1-port${n}`, ports: [`usb1-port${n}`], maxMbps, panel: null, placedBy: null, device: null, ...extra });
/** The sockets of a small desktop: four USB 2.0, six USB 3, an onboard network socket, a two-cage card, two screens. */
const desktop = () => ({
  model: 'Dell Inc. OptiPlex 5060',
  usb: [
    usb(10, 10000), usb(1, 10000), usb(2, 10000, { panel: 'front', placedBy: 'firmware' }),
    usb(3, 480, { device: device('1-3', 'USB 10/100/1000 LAN', 480, 'network', { interfaces: ['enx1'], fasterElsewhere: true }) }),
    usb(5, 480), usb(6, 10000, { panel: 'back', placedBy: 'you', device: device('2-1', 'Portable SSD', 10000, 'storage') }), usb(8, 10000),
    usb(9, 480, { device: device('1-9', 'Hub', 480, 'hub', { behind: [device('1-9.1', 'Keyboard', 1.5, 'keyboard'), device('1-9.2', 'Inner hub', 480, 'hub', { behind: [device('1-9.2.1', 'Mouse', 12, 'mouse')] })] }) }),
    usb(11, 480), usb(12, 10000),
  ],
  network: [
    { id: 'net:enp1s0f1', name: 'enp1s0f1', driver: 'i40e', socket: 'sfp', card: '0000:01:00', speedMbps: null, up: false, enabled: true, panel: null, placedBy: null },
    { id: 'net:enp1s0f0', name: 'enp1s0f0', driver: 'i40e', socket: 'sfp', card: '0000:01:00', speedMbps: 10000, up: true, enabled: true, panel: null, placedBy: null },
    { id: 'net:eno1', name: 'eno1', driver: 'e1000e', socket: 'rj45', card: '0000:00:1f', speedMbps: null, up: false, enabled: false, panel: null, placedBy: null },
  ],
  video: [{ id: 'video:DP-1', kind: 'DisplayPort', connected: false, panel: null, placedBy: null }, { id: 'video:DP-2', kind: 'DisplayPort', connected: true, panel: 'front', placedBy: 'you' }],
  internal: [],
});

test('speeds and standards read as people say them', () => {
  assert.deepEqual([1.5, 12, 480, 2500, 5000, 10000].map(speedWords), ['1.5 Mb/s', '12 Mb/s', '480 Mb/s', '2.5 Gb/s', '5 Gb/s', '10 Gb/s']);
  assert.deepEqual([12, 480, 5000, 10000, 40000].map(usbStandard), ['USB 1.1, up to 12 Mb/s', 'USB 2.0, up to 480 Mb/s', 'USB 3, up to 5 Gb/s', 'USB 3, up to 10 Gb/s', 'USB4, up to 40 Gb/s']);
  assert.deepEqual(['usb1-port3', 'usb12-port10', 'odd'].map(usbName), ['USB port 1-3', 'USB port 12-10', 'odd']);
  assert.deepEqual(['front', 'shelf', null].map(panelName), ['Front', 'Not placed', 'Not placed']);
});

test('each socket says what it is, what is in it and what state that leaves it in', () => {
  const views = socketViews(desktop());
  assert.equal(socketViews(null).length, 0);
  // In the order they are listed: USB by number, then network, then video.
  assert.deepEqual(views.map(v => v.id), ['usb1-port1', 'usb1-port2', 'usb1-port3', 'usb1-port5', 'usb1-port6', 'usb1-port8', 'usb1-port9', 'usb1-port10', 'usb1-port11', 'usb1-port12', 'net:eno1', 'net:enp1s0f0', 'net:enp1s0f1', 'video:DP-1', 'video:DP-2']);
  const of = id => views.find(v => v.id === id);
  assert.deepEqual([of('usb1-port1').state, of('usb1-port1').holds, of('usb1-port1').fast, of('usb1-port1').standard], ['free', 'Nothing plugged in', true, 'USB 3, up to 10 Gb/s']);
  // A gigabit adapter in a USB 2.0 socket is the thing to point out, with where it could go.
  const lan = of('usb1-port3');
  assert.deepEqual([lan.state, lan.holds, lan.fast], ['slow', 'USB 10/100/1000 LAN at 480 Mb/s', false]);
  assert.equal(lan.advice, 'This network adapter can go faster than USB 2.0, which is all this socket does. 5 USB 3 sockets are free.');
  assert.deepEqual([of('usb1-port6').state, of('usb1-port6').holds, of('usb1-port6').advice], ['used', 'Portable SSD at 10 Gb/s', null]);
  // A hub counts what is on it, through any hub below it, and not those hubs.
  assert.equal(of('usb1-port9').holds, 'Hub at 480 Mb/s, with 2 devices on it');
  assert.deepEqual(behindAll(of('usb1-port9').device).map(d => d.name), ['Keyboard', 'Inner hub', 'Mouse']);
  assert.deepEqual([of('net:eno1').state, of('net:eno1').holds, of('net:eno1').shape], ['off', 'Not used by any network', 'rj45']);
  assert.deepEqual([of('net:enp1s0f0').state, of('net:enp1s0f0').holds, of('net:enp1s0f0').shape, of('net:enp1s0f0').interfaceName], ['used', 'Link up at 10 Gb/s', 'sfp', 'enp1s0f0']);
  assert.deepEqual([of('net:enp1s0f1').state, of('net:enp1s0f1').holds], ['free', 'Nothing connected']);
  assert.deepEqual([of('video:DP-2').state, of('video:DP-2').name, of('video:DP-1').holds], ['used', 'DisplayPort 2', 'Nothing connected']);
  assert.deepEqual(tally(views), { usb: 10, usbUsed: 3, usbFast: 6, slow: 1, unplaced: 8 });
});

test('a socket is drawn where it was said to be, and on the shelf or the back when nobody said', () => {
  const views = socketViews(desktop());
  const of = id => views.find(v => v.id === id);
  assert.deepEqual([of('usb1-port2').face, of('usb1-port2').placedBy], ['front', 'firmware']);
  assert.deepEqual([of('usb1-port6').face, of('usb1-port6').placedBy], ['back', 'you']);
  assert.deepEqual([of('usb1-port1').face, of('usb1-port1').placedBy], ['shelf', null]);
  // Network and video sockets are nearly always on the back, and are drawn there until someone says otherwise.
  assert.deepEqual([of('net:eno1').face, of('net:eno1').placedBy], ['back', 'assumed']);
  assert.deepEqual([of('video:DP-1').face, of('video:DP-2').face, of('video:DP-2').placedBy], ['back', 'front', 'you']);
});

test('sockets are set out on their face without touching each other or the edge', () => {
  const views = socketViews(desktop());
  const slots = layoutSockets(views);
  assert.equal(slots.length, views.length);
  for (const face of ['front', 'back', 'shelf']) {
    const here = slots.filter(s => s.face === face), [across, up] = faceRoom(face);
    assert.ok(here.length > 0, face);
    for (const s of here) assert.ok(Math.abs(s.u) + s.w / 2 <= across / 2 && Math.abs(s.v) + s.h / 2 <= up / 2, `${s.id} is on the ${face}`);
    for (const a of here) for (const b of here) if (a.id < b.id) assert.ok(Math.abs(a.u - b.u) >= (a.w + b.w) / 2 || Math.abs(a.v - b.v) >= (a.h + b.h) / 2, `${a.id} and ${b.id} overlap`);
  }
  // Kinds keep together and in order: on the back, the drive's socket, then network, then video.
  const back = slots.filter(s => s.face === 'back').sort((a, b) => b.v - a.v || a.u - b.u).map(s => s.id);
  assert.deepEqual(back, ['usb1-port6', 'net:eno1', 'net:enp1s0f0', 'net:enp1s0f1', 'video:DP-1']);

  // Forty sockets on one face still fit on it.
  const many = Array.from({ length: 40 }, (_, i) => ({ ...views[0], id: `usb1-port${i + 20}`, face: 'front' }));
  const packed = layoutSockets(many);
  for (const s of packed) assert.ok(Math.abs(s.u) + s.w / 2 <= CASE.w / 2 && Math.abs(s.v) + s.h / 2 <= CASE.h / 2, `${s.id} fits`);
});

test('a point of a face lands on that face of the case, the right way round', () => {
  const { w, h, d } = CASE;
  assert.deepEqual(spot('front', 1, 0.5).position, [1, h / 2 + 0.5, d / 2]);
  // Seen from behind, right is the other way.
  assert.deepEqual(spot('back', 1, 0.5).position, [-1, h / 2 + 0.5, -d / 2]);
  assert.deepEqual(spot('left', 1, 0).position, [-w / 2, h / 2, 1]);
  assert.deepEqual(spot('right', 1, 0).position, [w / 2, h / 2, -1]);
  assert.deepEqual(spot('top', 1, 2).position, [1, h, -2]);
  const shelf = spot('shelf', 0, 0);
  assert.ok(shelf.position[2] > d / 2 && shelf.position[1] < 0.1, 'the shelf lies on the ground in front of the case');
  assert.deepEqual([spot('front', 0, 0).rotation, spot('back', 0, 0).rotation, spot('top', 0, 0).rotation], [[0, 0], [0, Math.PI], [-Math.PI / 2, 0]]);
});
