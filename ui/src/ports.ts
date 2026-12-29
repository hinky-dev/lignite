// The sockets on the router's own case, for the picture of it on the System page. The router says what
// sockets there are and what is in them (chassis.rs); this file decides what to call each one, what state
// it is in, and where on the case to draw it. Pure, so it can be tested; RouterCase.tsx only draws.

export type Panel = 'front' | 'back' | 'left' | 'right' | 'top';
/** Where a socket is drawn: a face of the case, or the shelf in front of it for sockets nobody has placed. */
export type Face = Panel | 'shelf';

export type UsbDevice = { path: string; name: string; vendor: string | null; speedMbps: number; kind: string; interfaces: string[]; behind: UsbDevice[]; fasterElsewhere: boolean };
export type UsbSocket = { id: string; ports: string[]; maxMbps: number; panel: string | null; placedBy: string | null; device: UsbDevice | null };
export type NetSocket = { id: string; name: string; driver: string | null; socket: string | null; card: string | null; speedMbps: number | null; up: boolean; enabled: boolean; panel: string | null; placedBy: string | null };
export type VideoSocket = { id: string; kind: string; connected: boolean; panel: string | null; placedBy: string | null };
export type Ports = { model: string | null; usb: UsbSocket[]; network: NetSocket[]; video: VideoSocket[]; internal: UsbDevice[] };

/** `used` has something in it, `slow` has something that would do better elsewhere, `free` is empty, `off` is a network socket no network uses. */
export type SocketState = 'used' | 'slow' | 'free' | 'off';
export type SocketShape = 'usb' | 'rj45' | 'sfp' | 'video';

export interface SocketView {
  id: string;
  group: 'usb' | 'net' | 'video';
  shape: SocketShape;
  /** What to call it: `USB port 1-3`, `eno1`, `DisplayPort 1`. */
  name: string;
  /** What kind of socket it is and how fast: `USB 3, up to 10 Gb/s`. */
  standard: string;
  /** A USB socket that can run faster than USB 2. Drawn with the blue insert such sockets have. */
  fast: boolean;
  state: SocketState;
  /** What is in it, in a line: `Portable SSD at 10 Gb/s`, `Nothing plugged in`. */
  holds: string;
  /** Anything worth pointing out, such as a fast device in a slow socket. */
  advice: string | null;
  face: Face;
  /** Who said where it is: `you`, `firmware`, `assumed` (network and video sockets are taken to be on the back), or nobody. */
  placedBy: 'you' | 'firmware' | 'assumed' | null;
  device: UsbDevice | null;
  /** The network interface behind a network socket. */
  interfaceName: string | null;
}

export const PANELS: Panel[] = ['front', 'back', 'left', 'right', 'top'];
export const panelName = (face: Face | null): string => ({ front: 'Front', back: 'Back', left: 'Left side', right: 'Right side', top: 'Top', shelf: 'Not placed' })[face ?? 'shelf'];

/** A speed in megabits a second, as people say it: `480 Mb/s`, `10 Gb/s`. */
export function speedWords(mbps: number): string {
  if (mbps >= 1000) { const g = mbps / 1000; return `${Number.isInteger(g) ? g : g.toFixed(1)} Gb/s`; }
  return `${Number.isInteger(mbps) ? mbps : mbps.toFixed(1)} Mb/s`;
}

/** What a USB socket of a given top speed is called. */
export function usbStandard(maxMbps: number): string {
  if (maxMbps <= 12) return `USB 1.1, up to ${speedWords(maxMbps)}`;
  if (maxMbps <= 480) return 'USB 2.0, up to 480 Mb/s';
  return `${maxMbps >= 40000 ? 'USB4' : 'USB 3'}, up to ${speedWords(maxMbps)}`;
}

export const deviceKindName = (kind: string): string =>
  ({ hub: 'Hub', storage: 'Drive', network: 'Network adapter', wireless: 'Radio', camera: 'Camera', printer: 'Printer', keyboard: 'Keyboard', mouse: 'Mouse', input: 'Input device', audio: 'Audio device', other: 'Device' })[kind] ?? 'Device';

/** `usb1-port3` is port 3 of controller 1. */
export const usbName = (id: string): string => { const m = /^usb(\d+)-port(\d+)$/.exec(id); return m ? `USB port ${m[1]}-${m[2]}` : id; };

const isPanel = (value: string | null): value is Panel => PANELS.includes(value as Panel);
const natural = (a: string, b: string) => a.localeCompare(b, 'en', { numeric: true });

/** Everything hanging off a hub, however deep. */
export function behindAll(device: UsbDevice | null): UsbDevice[] {
  return device ? device.behind.flatMap(d => [d, ...behindAll(d)]) : [];
}

/** Every socket of the case as the picture and the list show it. */
export function socketViews(ports: Ports | null | undefined): SocketView[] {
  if (!ports) return [];
  const freeFast = ports.usb.filter(s => !s.device && s.maxMbps > 480).length;
  const usb = ports.usb.map((s): SocketView => {
    const d = s.device, slow = !!d?.fasterElsewhere && s.maxMbps <= 480;
    const hanging = behindAll(d).filter(x => x.kind !== 'hub').length;
    return {
      id: s.id, group: 'usb', shape: 'usb', name: usbName(s.id), standard: usbStandard(s.maxMbps), fast: s.maxMbps > 480,
      state: d ? (slow ? 'slow' : 'used') : 'free',
      holds: d ? `${d.name} at ${speedWords(d.speedMbps)}${d.kind === 'hub' ? `, with ${hanging} ${hanging === 1 ? 'device' : 'devices'} on it` : ''}` : 'Nothing plugged in',
      advice: slow ? `This ${deviceKindName(d!.kind).toLowerCase()} can go faster than USB 2.0, which is all this socket does.${freeFast ? ` ${freeFast === 1 ? 'A USB 3 socket is' : `${freeFast} USB 3 sockets are`} free.` : ''}` : null,
      face: isPanel(s.panel) ? s.panel : 'shelf', placedBy: isPanel(s.panel) ? (s.placedBy === 'you' ? 'you' : 'firmware') : null,
      device: d, interfaceName: null,
    };
  });
  const net = ports.network.map((n): SocketView => ({
    id: n.id, group: 'net', shape: n.socket === 'sfp' ? 'sfp' : 'rj45', name: n.name,
    standard: n.socket === 'sfp' ? 'Network, module cage' : n.socket === 'rj45' ? 'Network, RJ45' : 'Network',
    fast: false, state: !n.enabled ? 'off' : n.up ? 'used' : 'free',
    holds: !n.enabled ? 'Not used by any network' : n.up ? `Link up${n.speedMbps ? ` at ${speedWords(n.speedMbps)}` : ''}` : 'Nothing connected',
    advice: null, face: isPanel(n.panel) ? n.panel : 'back', placedBy: isPanel(n.panel) ? (n.placedBy === 'you' ? 'you' : 'firmware') : 'assumed',
    device: null, interfaceName: n.name,
  }));
  const video = ports.video.map((v): SocketView => {
    const [, kind, number] = /^video:(.*)-(\d+)$/.exec(v.id) ?? [];
    return {
      id: v.id, group: 'video', shape: 'video', name: `${v.kind}${number ? ` ${number}` : ''}`, standard: kind ? `Video, ${v.kind}` : 'Video', fast: false,
      state: v.connected ? 'used' : 'free', holds: v.connected ? 'A screen is connected' : 'Nothing connected', advice: null,
      face: isPanel(v.panel) ? v.panel : 'back', placedBy: isPanel(v.panel) ? (v.placedBy === 'you' ? 'you' : 'firmware') : 'assumed', device: null, interfaceName: null,
    };
  });
  return [...usb.sort((a, b) => natural(a.id, b.id)), ...net.sort((a, b) => natural(a.id, b.id)), ...video.sort((a, b) => natural(a.id, b.id))];
}

/** The case: a plain box until a computer's own shape is known. Width, height and depth. */
export const CASE = { w: 8, h: 2.6, d: 7.6 };
/** How far in front of the case the shelf of unplaced sockets lies, and how deep it is. */
export const SHELF = { gap: 1.1, depth: 1.9 };
export const SOCKET_SIZE: Record<SocketShape, [number, number]> = { usb: [0.62, 0.28], rj45: [0.62, 0.52], sfp: [0.68, 0.42], video: [0.72, 0.28] };

export interface Slot { id: string; face: Face; u: number; v: number; w: number; h: number }

/** The room a face has for sockets: across and up, as someone facing it sees it. */
export function faceRoom(face: Face): [number, number] {
  if (face === 'front' || face === 'back') return [CASE.w, CASE.h];
  if (face === 'left' || face === 'right') return [CASE.d, CASE.h];
  if (face === 'top') return [CASE.w, CASE.d];
  return [CASE.w, SHELF.depth];
}

/**
 * Where on its face each socket is drawn. Nothing says where on a face a socket really is, so they are set
 * out in rows: USB first, then network, then video, each kind starting a new row when the one before it
 * leaves no room. `u` runs to the right and `v` up from the face's centre.
 */
export function layoutSockets(sockets: SocketView[]): Slot[] {
  const slots: Slot[] = [];
  const faces: Face[] = [...PANELS, 'shelf'];
  for (const face of faces) {
    const [across, up] = faceRoom(face);
    const margin = 0.55, gap = 0.3, groupGap = 0.75, rowGap = 0.32;
    const rows: Array<{ items: Array<{ s: SocketView; w: number; h: number; x: number }>; width: number; height: number }> = [];
    let row = { items: [] as Array<{ s: SocketView; w: number; h: number; x: number }>, width: 0, height: 0 };
    let lastGroup = '';
    for (const s of sockets.filter(x => x.face === face)) {
      const [w, h] = SOCKET_SIZE[s.shape];
      const lead = row.items.length ? (s.group === lastGroup ? gap : groupGap) : 0;
      if (row.items.length && row.width + lead + w > across - 2 * margin) { rows.push(row); row = { items: [], width: 0, height: 0 }; }
      const x = row.items.length ? row.width + (s.group === lastGroup ? gap : groupGap) : 0;
      row.items.push({ s, w, h, x }); row.width = x + w; row.height = Math.max(row.height, h); lastGroup = s.group;
    }
    if (row.items.length) rows.push(row);
    const total = rows.reduce((sum, r) => sum + r.height, 0) + rowGap * Math.max(0, rows.length - 1);
    // More rows than the face is tall: squeeze them together rather than draw off the case.
    const squeeze = Math.min(1, (up - 0.5) / Math.max(total, 0.001));
    let top = (total * squeeze) / 2;
    for (const r of rows) {
      const h = r.height * squeeze;
      for (const it of r.items) slots.push({ id: it.s.id, face, u: -r.width / 2 + it.x + it.w / 2, v: top - h / 2, w: it.w, h: it.h * squeeze });
      top -= h + rowGap * squeeze;
    }
  }
  return slots;
}

/**
 * A point of a face in the scene: where it is and how what is drawn there has to be turned so that it faces
 * outwards (turns about the x and y axes, in that order of writing). The case stands on the ground, centred,
 * with its front towards +z.
 */
export function spot(face: Face, u: number, v: number): { position: [number, number, number]; rotation: [number, number] } {
  const { w, h, d } = CASE;
  switch (face) {
    case 'front': return { position: [u, h / 2 + v, d / 2], rotation: [0, 0] };
    case 'back': return { position: [-u, h / 2 + v, -d / 2], rotation: [0, Math.PI] };
    case 'left': return { position: [-w / 2, h / 2 + v, u], rotation: [0, -Math.PI / 2] };
    case 'right': return { position: [w / 2, h / 2 + v, -u], rotation: [0, Math.PI / 2] };
    case 'top': return { position: [u, h, -v], rotation: [-Math.PI / 2, 0] };
    default: return { position: [u, 0.03, d / 2 + SHELF.gap + SHELF.depth / 2 - v], rotation: [-Math.PI / 2, 0] };
  }
}

/** How many sockets are in each state, for the line above the picture. */
export function tally(sockets: SocketView[]) {
  const usb = sockets.filter(s => s.group === 'usb');
  return { usb: usb.length, usbUsed: usb.filter(s => s.state !== 'free').length, usbFast: usb.filter(s => s.fast).length, slow: sockets.filter(s => s.state === 'slow').length, unplaced: sockets.filter(s => s.face === 'shelf').length };
}
