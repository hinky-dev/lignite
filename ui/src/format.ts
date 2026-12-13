// Display formatting and small IPv4 helpers. No runtime imports, so the test
// suite can load this file directly.

/** Bits per second → value and unit, e.g. 842.6 Mbps. */
export function rate(bps: number): { value: string; unit: string } {
  if (!Number.isFinite(bps) || bps <= 0) return { value: '0', unit: 'bps' };
  const units = ['bps', 'Kbps', 'Mbps', 'Gbps'];
  let v = bps, i = 0;
  while (v >= 1000 && i < units.length - 1) { v /= 1000; i++; }
  return { value: v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1), unit: units[i] };
}

export function rateText(bps: number) {
  const r = rate(bps);
  return `${r.value} ${r.unit}`;
}

export function bytes(n: number) {
  if (!Number.isFinite(n) || n <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)} ${units[i]}`;
}

export function count(n: number) {
  if (!Number.isFinite(n)) return '0';
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e4) return `${(n / 1e3).toFixed(1)}K`;
  return String(Math.round(n));
}

export function speed(mbps: number | null | undefined) {
  if (!mbps || mbps <= 0) return '—';
  return mbps >= 1000 ? `${+(mbps / 1000).toFixed(1)} Gbps` : `${mbps} Mbps`;
}

export function duration(seconds: number) {
  if (!Number.isFinite(seconds) || seconds < 0) return '—';
  const d = Math.floor(seconds / 86400), h = Math.floor((seconds % 86400) / 3600), m = Math.floor((seconds % 3600) / 60);
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m`;
  return `${Math.floor(seconds)}s`;
}

/** Unix seconds (or an ISO string) → local clock time. */
export function clock(time: number | string | null | undefined) {
  if (time === null || time === undefined || time === '') return '—';
  const date = typeof time === 'number' ? new Date(time * 1000) : new Date(time);
  if (Number.isNaN(date.getTime())) return String(time);
  return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false });
}

export function dateTime(time: number | null | undefined) {
  if (!time) return 'never';
  return new Date(time * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
}

export function percent(part: number, whole: number) {
  return whole > 0 ? `${((part / whole) * 100).toFixed(1)}%` : '0%';
}

export function ipToInt(address: string): number | null {
  const parts = address.split('.');
  if (parts.length !== 4 || parts.some(p => !/^\d{1,3}$/.test(p) || Number(p) > 255)) return null;
  return parts.reduce((sum, p) => sum * 256 + Number(p), 0);
}

export function intToIp(value: number) {
  return [24, 16, 8, 0].map(shift => Math.floor(value / 2 ** shift) % 256).join('.');
}

export function parseCidr(cidr: string | null | undefined): { address: number; prefix: number; network: number; broadcast: number } | null {
  if (!cidr) return null;
  const [a, p, ...rest] = cidr.split('/');
  const address = ipToInt(a || '');
  if (rest.length || address === null || !/^\d{1,2}$/.test(p || '') || Number(p) > 32) return null;
  const prefix = Number(p);
  const size = 2 ** (32 - prefix);
  const network = Math.floor(address / size) * size;
  return { address, prefix, network, broadcast: network + size - 1 };
}

export function cidrContains(cidr: string | null | undefined, address: string) {
  const c = parseCidr(cidr), ip = ipToInt(address);
  return !!c && ip !== null && ip >= c.network && ip <= c.broadcast;
}

/** First host address in `cidr` that is neither the router's own nor in `used`. */
export function nextFreeAddress(cidr: string, used: string[]): string | null {
  const c = parseCidr(cidr);
  if (!c || c.prefix > 30) return null;
  const taken = new Set(used.map(u => ipToInt(u.split('/')[0])).filter((n): n is number => n !== null));
  for (let candidate = c.network + 1; candidate < c.broadcast; candidate++) {
    if (candidate !== c.address && !taken.has(candidate)) return intToIp(candidate);
  }
  return null;
}
