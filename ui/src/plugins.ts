// What the console knows about plugins, and the edits it makes to a draft on
// their behalf. A plugin's settings mean nothing to the console: it only
// switches plugins on and off, hands them their defaults, and keeps the
// settings a manifest marks as lists of networks right when networks change.
// Pure, so it can be tested.

export type PluginInfo = {
  id: string; name: string; summary: string; version: string;
  origin: 'shipped' | 'local';
  /** In the configuration the router is running. */
  enabled: boolean;
  /** Why it cannot be used, or null. */
  problem: string | null;
  note: string | null;
  nav: { label: string; icon: string; parent?: string | null; after?: string | null };
  heading: { title: string; tagline: string };
  settings: unknown;
  zoneLists: string[];
  statusSecs: number;
  actions: Array<{ id: string; label: string }>;
};

export type PluginState = { enabled: boolean; settings: any };
type Cfg = { plugins: Record<string, PluginState> };

/** What the plugins change about a draft, as the router reports it. */
export type PluginSummary = {
  effects: { dnsUpstream?: number; routerResolver?: string; ipv6Off?: string; noIpv6Zones?: string[] };
  ipv6OffBy: string | null;
  noIpv6By: Record<string, string>;
  firewall: Array<{ plugin: string; text: string }>;
  failed: Array<{ plugin: string; why: string }>;
};

export const noSummary: PluginSummary = { effects: {}, ipv6OffBy: null, noIpv6By: {}, firewall: [], failed: [] };

export const pluginOn = (cfg: Cfg, id: string) => !!cfg.plugins?.[id]?.enabled;
export const anyPluginOn = (cfg: Cfg) => Object.values(cfg.plugins || {}).some(p => p.enabled);

/** Switches a plugin on or off in a draft. Its settings are kept either way; a first activation starts from the manifest's. */
export function setPluginEnabled(cfg: Cfg, info: Pick<PluginInfo, 'id' | 'settings'>, on: boolean) {
  cfg.plugins ||= {};
  const current = cfg.plugins[info.id];
  if (!current && !on) return;
  const settings = current && current.settings != null ? current.settings : structuredClone(info.settings ?? {});
  cfg.plugins[info.id] = { enabled: on, settings };
}

/** One word for the Plugins page, from where the draft and the router stand. */
export function pluginState(info: Pick<PluginInfo, 'problem'>, draftOn: boolean, appliedOn: boolean): { label: string; tone: 'on' | 'off' | 'pending' | 'problem' } {
  if (info.problem) return { label: draftOn || appliedOn ? 'Cannot run' : 'Unusable', tone: 'problem' };
  if (draftOn && appliedOn) return { label: 'On', tone: 'on' };
  if (draftOn) return { label: 'On after you apply', tone: 'pending' };
  if (appliedOn) return { label: 'Off after you apply', tone: 'pending' };
  return { label: 'Off', tone: 'off' };
}

const lists = (cfg: Cfg, plugins: Array<Pick<PluginInfo, 'id' | 'zoneLists'>>, change: (names: string[]) => string[]) => {
  for (const p of plugins) {
    const settings = cfg.plugins?.[p.id]?.settings;
    if (!settings || typeof settings !== 'object') continue;
    for (const key of p.zoneLists || []) if (Array.isArray(settings[key])) settings[key] = change(settings[key]);
  }
};

/** A network was renamed: every plugin setting that lists networks follows. */
export function renameInPlugins(cfg: Cfg, plugins: Array<Pick<PluginInfo, 'id' | 'zoneLists'>>, from: string, to: string) {
  lists(cfg, plugins, names => names.map(n => (n === from ? to : n)));
}

/** A network was removed: no plugin setting goes on naming it. */
export function dropFromPlugins(cfg: Cfg, plugins: Array<Pick<PluginInfo, 'id' | 'zoneLists'>>, zone: string) {
  lists(cfg, plugins, names => names.filter(n => n !== zone));
}

/**
 * Brings a configuration exported by an older Lignite up to date, the way
 * the router does when it reads one: version 1 kept Tor's settings in a
 * section of their own, which become the Tor plugin's, switched on if Tor
 * was in use.
 */
export function carryOver(config: any): any {
  if (!config || typeof config !== 'object' || config.version !== 1) return config;
  const { tor, ...rest } = config;
  const plugins = { ...(config.plugins || {}) };
  const inUse = tor && typeof tor === 'object' && ((typeof tor.scope === 'string' && tor.scope !== 'off') || tor.routerTraffic === 'tor');
  if (inUse && !plugins.tor) plugins.tor = { enabled: true, settings: tor };
  return { ...rest, version: 2, plugins };
}
