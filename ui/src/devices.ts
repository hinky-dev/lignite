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

/** `aa:bb:cc:dd:ee:ff` from the forms people paste; null for what is not one machine's hardware address. Mirrors the router. */
export function normaliseMac(input: string): string | null {
  let s = input.trim().toLowerCase().replace(/-/g, ':');
  if (/^[0-9a-f]{12}$/.test(s)) s = s.match(/../g)!.join(':');
  if (!/^([0-9a-f]{2}:){5}[0-9a-f]{2}$/.test(s) || s === '00:00:00:00:00:00') return null;
  return parseInt(s.slice(0, 2), 16) & 1 ? null : s;
}
