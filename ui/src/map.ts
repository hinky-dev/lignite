// The network map's model: what is drawn and where. One map serves every page,
// and it only draws what exists. An area is a network (or a VPN tunnel), a
// shape is a machine (the router, or a device on one of those networks), and
// a line is a firewall rule. Pure, so it can be tested without a browser.
import type { Config, Device, Host, Rule, VpnStatus } from './api';
import type { ZoneInfo, ZoneKind } from './topology';

export type Position = [number, number, number];

/** `online`: the router sees it now. `offline`: it has been seen before. `unseen`: configured, but the router has never observed it. */
export type NodeState = 'online' | 'offline' | 'unseen';

/** A machine on the map. */
export type MapNode = {
  /** The configured host's id when there is one; otherwise `device:<mac>` or `peer:<tunnel>:<key>`. */
  id: string;
  kind: 'host' | 'device' | 'peer';
  /** Id of the configured host this machine is, if any. Only those can be named in a rule as they are. */
  host: string | null;
  mac: string | null;
  name: string;
  address: string | null;
  zone: string;
  state: NodeState;
  /** Unix seconds; null when never seen or not known. */
  lastSeen: number | null;
  vendor: string | null;
  /** What kind of thing it is (`phone`, `printer`, …), when the router can tell. It decides the shape. */
  type: string | null;
  /** Its model or operating system, when it has said. */
  detail: string | null;
};

/** A handshake this recent means a VPN peer is connected (WireGuard renews about every two minutes while in use). */
export const PEER_FRESH_SECS = 180;

const addressNumber = (address: string | null) => {
  const parts = (address || '').split('.').map(Number);
  return parts.length === 4 && parts.every(n => Number.isInteger(n) && n >= 0 && n <= 255) ? parts.reduce((sum, n) => sum * 256 + n, 0) : Number.MAX_SAFE_INTEGER;
};

/** What to call a machine nobody has named. */
export function deviceName(d: { name: string | null; vendor: string | null; address: string | null; mac: string }): string {
  return d.name || (d.vendor && d.vendor !== 'Private address' ? `${d.vendor} device` : '') || d.address || d.mac;
}

/** The single address a VPN peer uses inside its tunnel, when it has exactly one. */
function peerAddress(allowed: string[]): string | null {
  const single = allowed.filter(a => /^(\d{1,3}\.){3}\d{1,3}(\/32)?$/.test(a));
  return single.length === 1 ? single[0].split('/')[0] : null;
}

/**
 * Every machine worth drawing: the configured hosts, every device the router
 * has seen on a local network (online or not), and the peers of each VPN
 * tunnel. A configured host and an observed device are one machine when the
 * MAC address matches, or failing that the address on the same network.
 */
export function mapNodes(config: Config, devices: Device[], vpn: VpnStatus | null, now: number): MapNode[] {
  const zones = new Set([...config.networks.map(n => n.name), ...config.vpn.wireguard.map(t => t.name)]);
  const out: MapNode[] = [];
  const taken = new Set<string>();
  const used = new Set<Device>();
  const add = (node: MapNode) => {
    if (!zones.has(node.zone) || taken.has(node.id)) return;
    taken.add(node.id);
    out.push(node);
  };

  for (const h of config.hosts) {
    const mac = h.mac ? h.mac.toLowerCase() : null;
    const d = (mac && devices.find(x => x.mac.toLowerCase() === mac)) || devices.find(x => !used.has(x) && x.address === h.address && x.zone === h.zone);
    if (d) used.add(d);
    add({
      id: h.id, kind: 'host', host: h.id, mac: mac || d?.mac.toLowerCase() || null, name: h.name, address: h.address, zone: h.zone,
      state: d ? (d.online ? 'online' : 'offline') : 'unseen', lastSeen: d?.lastSeen ?? null, vendor: d?.vendor ?? null, type: d?.kind ?? null, detail: d?.detail ?? null,
    });
  }

  for (const d of devices) {
    if (used.has(d) || !d.zone) continue;
    const mac = d.mac.toLowerCase();
    add({ id: `device:${mac}`, kind: 'device', host: null, mac, name: deviceName(d), address: d.address, zone: d.zone, state: d.online ? 'online' : 'offline', lastSeen: d.lastSeen, vendor: d.vendor, type: d.kind ?? null, detail: d.detail ?? null });
  }

  for (const tunnel of config.vpn.wireguard) {
    const live = vpn?.tunnels.find(t => t.name === tunnel.name);
    for (const peer of tunnel.peers) {
      const address = peerAddress(peer.allowedIps);
      const seen = live?.peers.find(p => p.publicKey === peer.publicKey)?.latestHandshake ?? null;
      const state: NodeState = seen ? (now - seen <= PEER_FRESH_SECS ? 'online' : 'offline') : 'unseen';
      const host = address ? out.find(n => n.kind === 'host' && n.zone === tunnel.name && n.address === address) : undefined;
      if (host) {
        // Already drawn as a configured host: it only gains what the tunnel knows.
        if (host.state === 'unseen') { host.state = state; host.lastSeen = seen; }
        continue;
      }
      add({ id: `peer:${tunnel.name}:${peer.publicKey}`, kind: 'peer', host: null, mac: null, name: peer.name || address || 'VPN peer', address, zone: tunnel.name, state, lastSeen: seen, vendor: null, type: null, detail: null });
    }
  }
  return out;
}

/**
 * Whether two lists of machines draw the same map. When a machine was last
 * heard from only shows for one that is offline, so a list that differs in
 * nothing else is the same picture and need not be drawn again.
 */
export function sameNodes(a: MapNode[], b: MapNode[]): boolean {
  const shown = (list: MapNode[]) => JSON.stringify(list.map(n => (n.state === 'online' ? { ...n, lastSeen: null } : n)));
  return a.length === b.length && shown(a) === shown(b);
}

/**
 * A machine that is not a configured host yet, as the host it would become if
 * a rule named it. Its address is reserved for it where the network hands out
 * addresses, so the rule keeps matching the same machine. Null without an address.
 */
export function hostFromNode(node: MapNode, dhcpZones: string[]): Host | null {
  if (node.host || !node.address) return null;
  return { id: node.id, name: node.name.slice(0, 48), address: node.address, zone: node.zone, mac: node.mac && dhcpZones.includes(node.zone) ? node.mac : null, position: [0, 0, 0] };
}

/**
 * Before a rule is saved, turn the not-yet-configured machines it names into
 * configured hosts. Returns the rule pointing at them and the hosts to add.
 * A machine whose address a host already has becomes that host.
 */
export function adoptEndpoints(rule: Rule, hosts: Host[], candidates: Host[], newId: () => string): { rule: Rule; added: Host[] } {
  const next = { ...rule };
  const added: Host[] = [];
  for (const side of ['source', 'destination'] as const) {
    const key = `${side}Host` as 'sourceHost' | 'destinationHost';
    const candidate = next[key] ? candidates.find(c => c.id === next[key]) : undefined;
    if (!candidate) continue;
    let host = [...hosts, ...added].find(h => h.address === candidate.address);
    if (!host) { host = { ...candidate, id: newId() }; added.push(host); }
    next[key] = host.id;
    next[side] = host.zone;
    next[`${side}Address` as 'sourceAddress' | 'destinationAddress'] = host.address;
  }
  return { rule: next, added };
}

// ---- Layout -----------------------------------------------------------------

/** A network's area on the ground: centre, width (x) and depth (z). */
export type Area = { zone: string; kind: ZoneKind; x: number; z: number; w: number; d: number; columns: number; count: number };
export type MapLayout = {
  areas: Record<string, Area>;
  /** Where each machine stands, by node id. */
  nodes: Record<string, Position>;
  /** How high each machine's shape reaches, which is where a rule's line meets it. */
  tops: Record<string, number>;
  bounds: { minX: number; maxX: number; minZ: number; maxZ: number };
};

/** A machine's shape on the map: its outline, and its width, height and depth. */
export type NodeShape = { form: 'box' | 'cylinder' | 'sphere' | 'gem' | 'hexagon'; w: number; h: number; d: number };

/** How far above the ground every shape starts. */
export const NODE_BASE = 0.03;

/**
 * Each kind of device has a shape that looks a little like it: a phone is a
 * thin upright slab, a television a wide thin one, a printer a low box, a
 * speaker a cylinder. A machine of no known kind is a plain cube. Every shape
 * fits in one cell of an area.
 */
export function nodeShape(type: string | null | undefined): NodeShape {
  switch (type) {
    case 'phone': return { form: 'box', w: 0.3, h: 0.54, d: 0.1 };
    case 'tablet': return { form: 'box', w: 0.5, h: 0.6, d: 0.1 };
    case 'computer': return { form: 'box', w: 0.66, h: 0.34, d: 0.5 };
    case 'tv': return { form: 'box', w: 0.8, h: 0.46, d: 0.08 };
    case 'speaker': return { form: 'cylinder', w: 0.4, h: 0.54, d: 0.4 };
    case 'printer': return { form: 'box', w: 0.7, h: 0.28, d: 0.54 };
    case 'console': return { form: 'box', w: 0.66, h: 0.16, d: 0.44 };
    case 'storage': return { form: 'box', w: 0.36, h: 0.6, d: 0.56 };
    case 'camera': return { form: 'sphere', w: 0.46, h: 0.46, d: 0.46 };
    case 'network': return { form: 'hexagon', w: 0.62, h: 0.24, d: 0.62 };
    case 'iot': return { form: 'gem', w: 0.5, h: 0.5, d: 0.5 };
    default: return { form: 'box', w: 0.5, h: 0.5, d: 0.5 };
  }
}

/** Distance between neighbouring machines. */
export const CELL = 1.3;
const PAD = 1.1;
/** Room at an area's outer edge for its name. */
const LABEL = 1.1;
const GAP = 1.6;
/** Clear ground around the router, which stands at the origin. */
export const CLEARANCE = 3.4;
/** Radius of the ring around the router that stands for "any network". */
export const ANY_RADIUS = 2.2;
const PER_ROW = 3;
const MIN_COLUMNS = 4;
const MAX_COLUMNS = 14;

function gridFor(count: number) {
  const columns = Math.max(MIN_COLUMNS, Math.min(MAX_COLUMNS, Math.ceil(Math.sqrt(count * 1.6))));
  return { columns, rows: Math.max(2, Math.ceil(count / columns)) };
}

/**
 * The router stands in the middle. What lies beyond it (upstream networks and
 * VPN tunnels) is laid out in rows behind it, local networks in rows in front.
 * Every area is as large as the machines on it need, and each machine stands
 * inside its own network's area, in address order.
 */
export function mapLayout(zones: ZoneInfo[], nodes: MapNode[]): MapLayout {
  const members: Record<string, MapNode[]> = {};
  for (const z of zones) members[z.name] = [];
  for (const n of nodes) members[n.zone]?.push(n);
  for (const list of Object.values(members)) list.sort((a, b) => addressNumber(a.address) - addressNumber(b.address) || a.id.localeCompare(b.id));

  const areas: Record<string, Area> = {};
  const place = (list: ZoneInfo[], side: 1 | -1) => {
    let edge = CLEARANCE;
    for (let start = 0; start < list.length; start += PER_ROW) {
      const row = list.slice(start, start + PER_ROW).map(z => {
        const { columns, rows } = gridFor(members[z.name].length);
        return { z, columns, w: columns * CELL + 2 * PAD, d: rows * CELL + 2 * PAD + LABEL };
      });
      const total = row.reduce((sum, a) => sum + a.w, 0) + GAP * (row.length - 1);
      const depth = Math.max(...row.map(a => a.d));
      let x = -total / 2;
      for (const a of row) {
        areas[a.z.name] = { zone: a.z.name, kind: a.z.kind, x: x + a.w / 2, z: side * (edge + a.d / 2), w: a.w, d: a.d, columns: a.columns, count: members[a.z.name].length };
        x += a.w + GAP;
      }
      edge += depth + GAP;
    }
  };
  place(zones.filter(z => z.kind !== 'lan'), -1);
  place(zones.filter(z => z.kind === 'lan'), 1);

  const positions: Record<string, Position> = {};
  const tops: Record<string, number> = {};
  for (const [zone, list] of Object.entries(members)) {
    const a = areas[zone];
    const side = a.z < 0 ? -1 : 1;
    const rows = Math.max(1, Math.ceil(list.length / a.columns));
    // The grid sits against the edge nearest the router; the name has the far edge.
    const centre = a.z - side * (LABEL / 2);
    list.forEach((n, i) => {
      const row = Math.floor(i / a.columns), inRow = Math.min(a.columns, list.length - row * a.columns);
      const x = a.x + ((i % a.columns) - (inRow - 1) / 2) * CELL;
      const z = centre + side * (row - (rows - 1) / 2) * CELL;
      positions[n.id] = [x, 0, z];
      tops[n.id] = NODE_BASE + nodeShape(n.type).h;
    });
  }

  const bounds = { minX: -CLEARANCE, maxX: CLEARANCE, minZ: -CLEARANCE, maxZ: CLEARANCE };
  for (const a of Object.values(areas)) {
    bounds.minX = Math.min(bounds.minX, a.x - a.w / 2); bounds.maxX = Math.max(bounds.maxX, a.x + a.w / 2);
    bounds.minZ = Math.min(bounds.minZ, a.z - a.d / 2); bounds.maxZ = Math.max(bounds.maxZ, a.z + a.d / 2);
  }
  return { areas, nodes: positions, tops, bounds };
}

/** Which area a point on the ground is in. */
export function areaAt(x: number, z: number, layout: MapLayout): string | undefined {
  return Object.values(layout.areas).find(a => Math.abs(x - a.x) <= a.w / 2 && Math.abs(z - a.z) <= a.d / 2)?.zone;
}

/** Where an area's name is written: the middle of its edge farthest from the router. */
export function areaLabelPoint(a: Area): Position {
  return [a.x, 0, a.z + (a.z < 0 ? -1 : 1) * (a.d / 2 - LABEL / 2)];
}

/** Height at which a rule's line meets the ground of an area. */
const GROUND = 0.06;
/** Height at which it meets the top of a machine of no known kind. */
export const NODE_TOP = NODE_BASE + nodeShape(null).h;

const edgeInset = 0.35;
/** The point on an area's border nearest to `toward`; from inside the area, the middle of the edge facing the router. */
function areaEnd(a: Area, toward: Position | null): Position {
  const halfW = a.w / 2 - edgeInset, halfD = a.d / 2 - edgeInset;
  const facing: Position = [a.x, GROUND, a.z - (a.z < 0 ? -1 : 1) * halfD];
  if (!toward) return facing;
  const dx = toward[0] - a.x, dz = toward[2] - a.z;
  if (Math.abs(dx) <= a.w / 2 && Math.abs(dz) <= a.d / 2) return facing;
  return [a.x + Math.max(-halfW, Math.min(halfW, dx)), GROUND, a.z + Math.max(-halfD, Math.min(halfD, dz))];
}

function anyEnd(toward: Position | null): Position {
  const length = toward ? Math.hypot(toward[0], toward[2]) : 0;
  if (!toward || length < 0.001) return [0, GROUND, ANY_RADIUS];
  return [(toward[0] / length) * ANY_RADIUS, GROUND, (toward[2] / length) * ANY_RADIUS];
}

/** The endpoint ids of a rule: a machine's node id, or `zone:<name>` for a whole network. */
export const ruleSource = (r: Rule) => r.sourceHost || `zone:${r.source}`;
export const ruleDestination = (r: Rule) => r.destinationHost || `zone:${r.destination}`;

/** The middle of what an endpoint id names, for aiming at; null when the map does not have it. */
function centreOf(id: string, layout: MapLayout): Position | null {
  if (layout.nodes[id]) return layout.nodes[id];
  if (id === 'zone:Any') return [0, 0, 0];
  const a = id.startsWith('zone:') ? layout.areas[id.slice(5)] : undefined;
  return a ? [a.x, 0, a.z] : null;
}

function endOf(id: string, toward: Position | null, layout: MapLayout): Position | null {
  const node = layout.nodes[id];
  if (node) return [node[0], layout.tops[id] ?? NODE_TOP, node[2]];
  if (id === 'zone:Any') return anyEnd(toward);
  const a = id.startsWith('zone:') ? layout.areas[id.slice(5)] : undefined;
  return a ? areaEnd(a, toward) : null;
}

/**
 * The two ends of the line between two endpoints. A machine's end is the
 * machine itself; a network's end is the point of its border nearest the other
 * end, so a line never needs a stand-in shape to land on. Null when either
 * endpoint is not on the map.
 */
export function connectionEnds(from: string, to: string, layout: MapLayout): { a: Position; b: Position } | null {
  const fromCentre = centreOf(from, layout), toCentre = centreOf(to, layout);
  if (!fromCentre || !toCentre) return null;
  if (from === to) { const a = endOf(from, null, layout)!; return { a, b: [...a] as Position }; }
  const a = endOf(from, toCentre, layout)!;
  const b = endOf(to, a, layout)!;
  return { a, b };
}

/** One rule's line; rules between the same two endpoints get a lane each so they do not overlap. */
export type RuleLine = { rule: Rule; a: Position; b: Position; lane: number };

export function ruleLines(rules: Rule[], layout: MapLayout): RuleLine[] {
  const lanes: Record<string, number> = {};
  const out: RuleLine[] = [];
  for (const rule of rules) {
    const from = layout.nodes[ruleSource(rule)] ? ruleSource(rule) : `zone:${rule.source}`;
    const to = layout.nodes[ruleDestination(rule)] ? ruleDestination(rule) : `zone:${rule.destination}`;
    const ends = connectionEnds(from, to, layout);
    if (!ends) continue;
    const key = [from, to].sort().join('/');
    const lane = lanes[key] || 0;
    lanes[key] = lane + 1;
    out.push({ rule, ...ends, lane });
  }
  return out;
}

/** How many machines a network has, and how many are online, as its area's caption. */
export function areaCaption(kind: ZoneKind, nodes: MapNode[]): string {
  const online = nodes.filter(n => n.state === 'online').length;
  if (kind === 'wan') return nodes.length ? `Internet · ${nodes.length} ${nodes.length === 1 ? 'host' : 'hosts'}` : 'Internet';
  if (kind === 'vpn') return nodes.length ? `VPN tunnel · ${online} of ${nodes.length} connected` : 'VPN tunnel · no peers';
  return nodes.length ? `${nodes.length} ${nodes.length === 1 ? 'device' : 'devices'} · ${online} online` : 'No devices seen';
}

/** A machine's state in words, for the map's tooltip and the pages around it. */
export function nodeStatus(node: MapNode, now: number): string {
  if (node.state === 'online') return node.kind === 'peer' ? 'Connected' : 'Online';
  if (node.state === 'unseen') return node.kind === 'peer' ? 'Never connected' : 'Not observed by the router';
  if (!node.lastSeen) return 'Offline';
  const s = now - node.lastSeen;
  const ago = !Number.isFinite(s) || s < 90 ? 'moments ago' : s < 7200 ? `${Math.floor(s / 60)} min ago` : s < 172800 ? `${Math.floor(s / 3600)} h ago` : `${Math.floor(s / 86400)} days ago`;
  return `Offline · seen ${ago}`;
}

/** Whether a rule is about what is selected: a network's own rules, or for a machine the rules naming it and its network's. */
export function ruleTouches(rule: Rule, selected: string, nodes: MapNode[]): boolean {
  if (selected.startsWith('zone:')) {
    const zone = selected.slice(5);
    return [rule.source, rule.destination].some(end => end === 'Any' || end === zone);
  }
  const node = nodes.find(n => n.id === selected);
  if (!node) return false;
  const side = (zone: string, host: string | undefined, address: string | undefined) =>
    host ? host === node.id : address ? address === node.address && zone === node.zone : zone === 'Any' || zone === node.zone;
  return side(rule.source, rule.sourceHost, rule.sourceAddress) || side(rule.destination, rule.destinationHost, rule.destinationAddress);
}
