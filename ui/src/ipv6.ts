// Which networks take part in IPv6, worded for the console. Mirrors the router's rule
// (crates/lignite-core: Config::ipv6_active and ipv6_networks). Pure, so it can be tested.

type Net = { name: string; kind: 'wan' | 'lan'; ipv6: boolean };
type Cfg = {
  ipv6: { enabled: boolean };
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
