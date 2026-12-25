// Which networks take part in IPv6, worded for the console. Mirrors the router's rule
// (crates/lignite-core: Config::ipv6_active and ipv6_networks). Pure, so it can be tested.

type Net = { name: string; kind: 'wan' | 'lan'; ipv6: boolean };
type Cfg = {
  ipv6: { enabled: boolean; order?: string[] };
  tor: { scope: 'off' | 'networks' | 'all'; networks: string[]; routerTraffic: 'direct' | 'tor' };
  portal: { enabled: boolean; networks: string[] };
};

/** Whether IPv6 is really in use: switched on, and not ruled out by sending everything through Tor. */
export function ipv6Active(cfg: Cfg): boolean {
  return cfg.ipv6.enabled && cfg.tor.scope !== 'all' && cfg.tor.routerTraffic !== 'tor';
}

/** Whether a network takes part, and how to say so. */
export function ipv6Part(cfg: Cfg, n: Net): { takes: boolean; text: string } {
  if (!cfg.ipv6.enabled) return { takes: false, text: 'Off' };
  if (!ipv6Active(cfg)) return { takes: false, text: 'Off while Tor carries everything' };
  if (!n.ipv6) return { takes: false, text: 'Switched off for this network' };
  if (n.kind === 'wan') return { takes: true, text: 'Asks the provider' };
  if (cfg.tor.scope === 'networks' && cfg.tor.networks.includes(n.name)) return { takes: false, text: 'None: this network is behind Tor' };
  if (cfg.portal.enabled && cfg.portal.networks.includes(n.name)) return { takes: false, text: 'None: this network is behind the guest portal' };
  return { takes: true, text: 'Hands addresses to devices' };
}

/**
 * The local networks that take part, in the order they are given a share of
 * the provider's block: those named in `ipv6.order` first, the rest as listed.
 * A provider that hands out a single block gives IPv6 to the first only.
 */
export function ipv6Order(cfg: Cfg, networks: Net[]): string[] {
  const named = cfg.ipv6.order || [];
  const rank = (name: string) => { const i = named.indexOf(name); return i < 0 ? Number.MAX_SAFE_INTEGER : i; };
  return networks
    .filter(n => n.kind === 'lan' && ipv6Part(cfg, n).takes)
    .map((n, listed) => ({ name: n.name, listed }))
    .sort((a, b) => rank(a.name) - rank(b.name) || a.listed - b.listed)
    .map(n => n.name);
}

/** The order to store so that `name` is first in line and the others keep their places. */
export function makeFirst(cfg: Cfg, networks: Net[], name: string): string[] {
  return [name, ...ipv6Order(cfg, networks).filter(n => n !== name)];
}

/** 1st, 2nd, 3rd, 4th … */
export function ordinal(n: number): string {
  const tens = n % 100;
  if (tens >= 11 && tens <= 13) return `${n}th`;
  return `${n}${['th', 'st', 'nd', 'rd'][n % 10] || 'th'}`;
}
