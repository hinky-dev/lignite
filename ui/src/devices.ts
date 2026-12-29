// How the Devices list words what the router reports. Pure, so it can be tested.

export type DeviceLike = { online: boolean; lastSeen: number | null; addressing: 'reserved' | 'dhcp' | 'static'; leaseExpires: number | null };

/** A span of seconds as people say it: "moments ago", "12 min ago", "3 h ago", "5 days ago". */
export function ago(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 90) return 'moments ago';
  if (seconds < 7200) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 172800) return `${Math.floor(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86400)} days ago`;
}

/**
 * `settled` is false for the first seconds after the list is opened, while the
 * router is still asking quiet machines whether they are there: until then a
 * machine that is not known to be online is "checking", not "offline".
 */
export function deviceStatus(device: DeviceLike, now: number, settled: boolean, wakeSentAt?: number): { text: string; tone: 'up' | 'down' | 'pending' } {
  if (device.online) return { text: 'Online', tone: 'up' };
  if (wakeSentAt !== undefined && now - wakeSentAt < 120) return { text: 'Wake sent · waiting', tone: 'pending' };
  if (!settled) return { text: 'Checking…', tone: 'pending' };
  return { text: device.lastSeen ? `Offline · seen ${ago(now - device.lastSeen)}` : 'Offline · never seen', tone: 'down' };
}

export function addressFrom(device: DeviceLike): string {
  if (device.addressing === 'reserved') return 'Reserved';
  if (device.addressing === 'dhcp') return device.leaseExpires ? 'DHCP' : 'DHCP · lease ended';
  return 'Set on the device';
}

/** Ports that speak TLS by habit; the rest are tried as plain http. */
const SECURE_PORTS = new Set([443, 8443, 5001]);

/**
 * Where a device's own web page is, for a port found open on it. The address
 * comes from the router and is only used if it is a plain IPv4 address, so
 * nothing else can end up in a link.
 */
export function webLink(address: string | null, port: number): { href: string; label: string; secure: boolean } | null {
  const parts = (address || '').split('.');
  const plain = parts.length === 4 && parts.every(p => /^\d{1,3}$/.test(p) && Number(p) <= 255);
  if (!plain || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  const secure = SECURE_PORTS.has(port);
  const usual = port === (secure ? 443 : 80);
  return { href: `${secure ? 'https' : 'http'}://${address}${usual ? '' : `:${port}`}/`, label: String(port), secure };
}

/** What the web pages column says when there are no links to show. */
export function portsNote(device: { online: boolean; ports: number[] | null }): string {
  if (device.ports === null) return device.online ? 'Not looked at' : '—';
  return device.ports.length ? '' : 'None found';
}

export type SortKey = 'name' | 'address' | 'network' | 'status';
export type Sort = { key: SortKey; descending: boolean } | null;
type Sortable = DeviceLike & { mac: string; name: string | null; address: string | null; zone: string | null };

const addressNumber = (address: string | null) => {
  const parts = (address || '').split('.').map(Number);
  return parts.length === 4 && parts.every(n => Number.isInteger(n) && n >= 0 && n <= 255) ? parts.reduce((sum, n) => sum * 256 + n, 0) : Number.MAX_SAFE_INTEGER;
};
const text = (a: string | null, b: string | null) => (a === null || b === null ? 0 : a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true }));

/**
 * The list in the order a column header asks for; `null` keeps the router's
 * own order. Machines without a value for the column (no name, no network)
 * stay at the end either way, and ties fall back to address, so a sort by
 * network lists each network's machines in address order.
 */
export function sortDevices<T extends Sortable>(devices: T[], sort: Sort): T[] {
  if (!sort) return devices;
  const flip = sort.descending ? -1 : 1;
  const missingLast = (a: unknown, b: unknown) => Number(a === null) - Number(b === null);
  const byAddress = (a: T, b: T) => addressNumber(a.address) - addressNumber(b.address) || a.mac.localeCompare(b.mac);
  const compare: Record<SortKey, (a: T, b: T) => number> = {
    name: (a, b) => missingLast(a.name, b.name) || flip * text(a.name, b.name),
    address: (a, b) => missingLast(a.address, b.address) || flip * byAddress(a, b),
    network: (a, b) => missingLast(a.zone, b.zone) || flip * text(a.zone, b.zone),
    // Online first, then most recently seen.
    status: (a, b) => flip * (Number(b.online) - Number(a.online) || (b.lastSeen ?? 0) - (a.lastSeen ?? 0)),
  };
  return [...devices].sort((a, b) => compare[sort.key](a, b) || byAddress(a, b));
}

/** What clicking a column header does: ascending, then descending, then back to the router's order. */
export function nextSort(current: Sort, key: SortKey): Sort {
  if (current?.key !== key) return { key, descending: false };
  return current.descending ? null : { key, descending: true };
}

/** The kinds of device the router tells apart, in the order they are offered. */
export const KIND_NAMES: Record<string, string> = {
  phone: 'Phone', tablet: 'Tablet', computer: 'Computer', tv: 'TV or streaming box', speaker: 'Speaker', printer: 'Printer',
  console: 'Games console', storage: 'Network storage', camera: 'Camera', network: 'Network equipment', iot: 'Smart-home device', other: 'Something else',
};

export const kindName = (kind: string | null | undefined): string => (kind ? KIND_NAMES[kind] || kind : 'Not known');

/** How sure the kind is, in words: what it rests on. */
export function kindBasis(from: string | null | undefined): string {
  switch (from) {
    case 'label': return 'You said so';
    case 'announcement': return 'It announces itself';
    case 'request': return 'From how it asks for its address';
    case 'name': return 'A guess from its name';
    case 'vendor': return 'A guess from its vendor';
    default: return '';
  }
}

/** The line under a device's kind: its model or system, and what the kind rests on. */
export function kindNote(device: { kind: string | null; kindFrom: string | null; detail: string | null }): string {
  return [device.detail, device.kind ? kindBasis(device.kindFrom) : ''].filter(Boolean).join(' · ');
}
