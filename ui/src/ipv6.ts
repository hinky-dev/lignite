// Which networks take part in IPv6, worded for the console. Mirrors the router's rule
// (crates/lignite-core: Resolved::ipv6_active and ipv6_networks); what plugins
// change about it comes from the router, which is the one that asks them. Pure, so it can be tested.

type Net = { name: string; kind: 'wan' | 'lan'; ipv6: boolean };
type Cfg = {
  ipv6: { enabled: boolean; order?: string[] };
  portal: { enabled: boolean; networks: string[] };
};
/** What the switched-on plugins say about IPv6 for this configuration, as the router reports it. */
export type Ipv6Effects = {
  /** Set when a plugin rules IPv6 out altogether. */
  ipv6Off?: string;
  /** Networks a plugin keeps out of IPv6. */
  noIpv6Zones?: string[];
  /** The names of the plugins responsible, for saying who. */
  ipv6OffBy?: string | null;
  noIpv6By?: Record<string, string>;
};

/** Whether IPv6 is really in use: switched on, and not ruled out by a plugin. */
export function ipv6Active(cfg: Cfg, fx: Ipv6Effects = {}): boolean {
  return cfg.ipv6.enabled && !fx.ipv6Off;
}

/** Whether a network takes part, and how to say so. */
export function ipv6Part(cfg: Cfg, n: Net, fx: Ipv6Effects = {}): { takes: boolean; text: string } {
  if (!cfg.ipv6.enabled) return { takes: false, text: 'Off' };
  if (!ipv6Active(cfg, fx)) return { takes: false, text: fx.ipv6OffBy ? `Off while ${fx.ipv6OffBy} rules it out` : 'Off: a plugin rules it out' };
  if (!n.ipv6) return { takes: false, text: 'Switched off for this network' };
  if (n.kind === 'wan') return { takes: true, text: 'Asks the provider' };
  if (fx.noIpv6Zones?.includes(n.name)) return { takes: false, text: fx.noIpv6By?.[n.name] ? `None: this network is behind ${fx.noIpv6By[n.name]}` : 'None: a plugin keeps this network out' };
  if (cfg.portal.enabled && cfg.portal.networks.includes(n.name)) return { takes: false, text: 'None: this network is behind the guest portal' };
  return { takes: true, text: 'Hands addresses to devices' };
}

/**
 * The local networks that take part, in the order they are given a share of
 * the provider's block: those named in `ipv6.order` first, the rest as listed.
 * A provider that hands out a single block gives IPv6 to the first only.
 */
export function ipv6Order(cfg: Cfg, networks: Net[], fx: Ipv6Effects = {}): string[] {
  const named = cfg.ipv6.order || [];
  const rank = (name: string) => { const i = named.indexOf(name); return i < 0 ? Number.MAX_SAFE_INTEGER : i; };
  return networks
    .filter(n => n.kind === 'lan' && ipv6Part(cfg, n, fx).takes)
    .map((n, listed) => ({ name: n.name, listed }))
    .sort((a, b) => rank(a.name) - rank(b.name) || a.listed - b.listed)
    .map(n => n.name);
}

/** The order to store so that `name` is first in line and the others keep their places. */
export function makeFirst(cfg: Cfg, networks: Net[], name: string, fx: Ipv6Effects = {}): string[] {
  return [name, ...ipv6Order(cfg, networks, fx).filter(n => n !== name)];
}

/** 1st, 2nd, 3rd, 4th … */
export function ordinal(n: number): string {
  const tens = n % 100;
  if (tens >= 11 && tens <= 13) return `${n}th`;
  return `${n}${['th', 'st', 'nd', 'rd'][n % 10] || 'th'}`;
}
