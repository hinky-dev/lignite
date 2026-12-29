// The history of connections, for the Traffic page: what to ask the router, and how to word what it
// answers. The router does the counting (traffic.rs). Pure, so it can be tested.

export type Top = { key: string; label: string | null; connections: number; bytesOut: number; bytesIn: number };
export type Bucket = { time: number; connections: number; bytesOut: number; bytesIn: number };
export type Flow = {
  end: number; secs: number; open: boolean;
  /** The machine's hardware address where the router knew it. */
  device: string | null;
  local: string; remote: string; port: number; proto: number;
  dir: 'out' | 'in' | 'local';
  network: string | null;
  /** The name the machine asked for, and the site that name belongs to. */
  name: string | null; site: string | null;
  country: string | null; owner: number | null; ownerName: string | null;
  bytesOut: number; bytesIn: number;
};
export type Summary = {
  from: number; to: number; bucketSecs: number;
  connections: number; open: number; bytesOut: number; bytesIn: number; unnamed: number;
  timeline: Bucket[]; devices: Top[]; countries: Top[]; sites: Top[]; owners: Top[]; flows: Flow[];
};
export type TrafficStatus = {
  enabled: boolean; collecting: boolean; problem: string | null;
  connections: number; open: number; oldest: number | null; newest: number | null;
  memoryBytes: number; roomFor: number; days: number; names: number;
  geo: { loaded: boolean; month: string | null; updated: number | null; error: string | null; countries: number; networks: number };
};

/** What narrows the view. An empty string means "any". */
export type Filters = { device: string; network: string; country: string; site: string; owner: string; dir: string };
export const NO_FILTERS: Filters = { device: '', network: '', country: '', site: '', owner: '', dir: '' };

export const SPANS: Array<{ id: string; label: string; secs: number }> = [
  { id: '1h', label: 'Hour', secs: 3600 },
  { id: '24h', label: 'Day', secs: 86_400 },
  { id: '7d', label: 'Week', secs: 7 * 86_400 },
  { id: '30d', label: 'Month', secs: 30 * 86_400 },
];

/** The question to put to the router: the span up to now, the filters that are set, and how many single connections to list. */
export function question(spanSecs: number, filters: Filters, now: number, limit = 200): string {
  const q = new URLSearchParams({ from: String(Math.max(0, Math.floor(now) - spanSecs)), limit: String(limit) });
  for (const [k, v] of Object.entries(filters)) if (v.trim()) q.set(k, v.trim());
  return q.toString();
}

/** A country by name: `DE` is Germany. An empty code is a place nobody could name. */
export function countryName(code: string | null | undefined, names?: { of(code: string): string | undefined }): string {
  if (!code) return 'Not known';
  try {
    const display = names ?? new Intl.DisplayNames(['en'], { type: 'region' });
    return display.of(code.toUpperCase()) || code;
  } catch {
    return code;
  }
}

const TCP = 6, UDP = 17;
export const protocolName = (proto: number): string => ({ 1: 'ICMP', 6: 'TCP', 17: 'UDP', 47: 'GRE', 50: 'ESP', 58: 'ICMPv6', 132: 'SCTP' })[proto] ?? `protocol ${proto}`;

/** What a port is usually for, in plain words, or the port itself. */
export function serviceName(port: number, proto: number): string {
  if (proto === 1 || proto === 58) return 'Ping';
  if (proto !== TCP && proto !== UDP) return protocolName(proto);
  const known: Record<number, string> = {
    20: 'File transfer (FTP)', 21: 'File transfer (FTP)', 22: 'Remote login (SSH)', 23: 'Telnet', 25: 'Mail, sending', 53: 'DNS', 80: 'Web, not encrypted',
    110: 'Mail (POP)', 123: 'Time (NTP)', 143: 'Mail (IMAP)', 445: 'File sharing (SMB)', 465: 'Mail, sending', 587: 'Mail, sending', 853: 'DNS, encrypted',
    993: 'Mail (IMAP)', 995: 'Mail (POP)', 1194: 'VPN (OpenVPN)', 1883: 'Device messages (MQTT)', 3389: 'Remote desktop', 3478: 'Calls (STUN)', 3479: 'Calls (STUN)',
    4500: 'VPN (IPsec)', 5060: 'Calls (SIP)', 5061: 'Calls (SIP)', 5222: 'Messaging', 5223: 'Push notifications', 5228: 'Push notifications', 5349: 'Calls (STUN)',
    8080: 'Web, not encrypted', 8443: 'Web', 8883: 'Device messages (MQTT)', 51820: 'VPN (WireGuard)',
  };
  if (port === 443) return proto === UDP ? 'Web (QUIC)' : 'Web';
  if (port === 500 && proto === UDP) return 'VPN (IPsec)';
  if (port >= 6881 && port <= 6889) return 'BitTorrent';
  return known[port] ?? `${protocolName(proto)} ${port}`;
}

/** What to call the far end of a connection: the name the machine asked for, else the address. */
export const destination = (f: Pick<Flow, 'name' | 'remote'>): string => f.name || f.remote;

type Known = { mac: string; name: string | null; address: string | null };
/** A machine in a top list is its hardware address, or its address when the router never learned that. */
export function machineName(key: string, devices: Known[]): { name: string; detail: string } {
  const d = devices.find(x => x.mac === key) ?? devices.find(x => x.address === key);
  if (d?.name) return { name: d.name, detail: d.address && d.address !== d.name ? d.address : key };
  return { name: d?.address || key, detail: d && d.address ? key : '' };
}

export const directionName = (dir: string): string => ({ out: 'Outgoing', in: 'Incoming', local: 'Between local networks' })[dir] ?? dir;

/** The filters that are set, as removable labels. */
export function filterLabels(f: Filters, devices: Known[], owners: Top[]): Array<{ key: keyof Filters; label: string }> {
  const out: Array<{ key: keyof Filters; label: string }> = [];
  if (f.device) out.push({ key: 'device', label: `Machine: ${machineName(f.device, devices).name}` });
  if (f.network) out.push({ key: 'network', label: `Network: ${f.network}` });
  if (f.country) out.push({ key: 'country', label: `Country: ${countryName(f.country)}` });
  if (f.site) out.push({ key: 'site', label: `Site: ${f.site}` });
  if (f.owner) out.push({ key: 'owner', label: `Company: ${owners.find(o => o.key === f.owner)?.label || `network ${f.owner}`}` });
  if (f.dir) out.push({ key: 'dir', label: directionName(f.dir) });
  return out;
}

/** How long a connection lasted: `8 s`, `4 min`, `2 h 5 min`, `3 days`. */
export function lasted(secs: number): string {
  if (secs < 60) return `${Math.max(0, Math.round(secs))} s`;
  if (secs < 3600) return `${Math.round(secs / 60)} min`;
  if (secs < 86_400) { const h = Math.floor(secs / 3600), m = Math.round((secs % 3600) / 60); return m ? `${h} h ${m} min` : `${h} h`; }
  const d = Math.round(secs / 86_400);
  return `${d} ${d === 1 ? 'day' : 'days'}`;
}

/** A moment on the graph's axis or in its tooltip: the time of day for short steps, the day for long ones. */
export function stepLabel(time: number, bucketSecs: number, locale?: string): string {
  const d = new Date(time * 1000);
  if (bucketSecs >= 86_400) return d.toLocaleDateString(locale, { month: 'short', day: 'numeric' });
  const clock = d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hour12: false });
  return bucketSecs >= 3600 ? `${d.toLocaleDateString(locale, { month: 'short', day: 'numeric' })}, ${clock}` : clock;
}

export type Bar = { x: number; w: number; y: number; h: number; bucket: Bucket };
/** A round figure at or above a value, for the top of a graph: 1, 2 or 5 times a power of ten (of 1024 for bytes). */
export function roundAbove(value: number): number {
  if (!(value > 0)) return 1;
  // Whole units of bytes read better than powers of ten: 512 MB, not 500 MB.
  const unit = 1024 ** Math.floor(Math.log(value) / Math.log(1024));
  const scaled = value / unit;
  const step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1024].find(s => s >= scaled) ?? 1024;
  return step * unit;
}

/** The bars of the graph over time: one a step, as tall as the bytes moved in it, on a baseline at the bottom. */
export function bars(timeline: Bucket[], width: number, height: number): { bars: Bar[]; top: number } {
  const top = roundAbove(Math.max(0, ...timeline.map(b => b.bytesOut + b.bytesIn)));
  const slot = timeline.length ? width / timeline.length : width;
  const gap = Math.min(2, slot * 0.25);
  return {
    top,
    bars: timeline.map((bucket, i) => {
      const total = bucket.bytesOut + bucket.bytesIn;
      // Anything at all shows as at least a hairline: a quiet step is not an empty one.
      const h = total > 0 ? Math.max(1, (total / top) * height) : 0;
      return { x: i * slot + gap / 2, w: Math.max(0.5, slot - gap), y: height - h, h, bucket };
    }),
  };
}

/** The bar under a point across the graph, for the tooltip. */
export const barAt = (all: Bar[], x: number, width: number): Bar | null => (all.length ? all[Math.min(all.length - 1, Math.max(0, Math.floor((x / width) * all.length)))] : null);

/** A row's share of the bytes in its list, as a percentage for the bar behind it. */
export function share(row: Top, rows: Top[]): number {
  const most = Math.max(0, ...rows.map(r => r.bytesOut + r.bytesIn));
  return most > 0 ? Math.max(1, Math.round(((row.bytesOut + row.bytesIn) / most) * 100)) : 0;
}

/** Whether what the router last said means the view is out of date: something new was recorded, and it was not just asked. */
export function shouldAskAgain(status: Pick<TrafficStatus, 'newest' | 'open'> | null, seen: { newest: number | null; open: number; asked: number }, now: number): boolean {
  if (!status || now - seen.asked < 10) return false;
  return status.newest !== seen.newest || status.open !== seen.open;
}

/** How full the history's memory is, as a percentage. */
export const fullness = (s: Pick<TrafficStatus, 'connections' | 'roomFor'>): number => (s.roomFor > 0 ? Math.min(100, Math.round((s.connections / s.roomFor) * 100)) : 0);
