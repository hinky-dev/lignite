// Upstream networks and their order: which one carries the traffic when there
// are several, as the configuration asks and as the router reports it. Kept
// free of imports (types aside) so it can be tested as it is.

type Net = { name: string; kind: 'wan' | 'lan'; address?: string | null; gateway?: string | null; metric?: number | null };
type Live = { zone: string; up?: boolean; defaultMetric?: number | null };
type RuleLike = { id: string; name: string; source: string; destination: string; action: string; enabled: boolean; destinationHost?: string | null; nat?: unknown };

/** The metric a default route gets when none is asked for: learned by DHCP, or written down. */
export const METRIC_DHCP = 1024;
export const METRIC_STATIC = 0;

/** Whether a network gives the router a way out: it asks for its address, or names a gateway. */
export function providesRoute(n: Net): boolean {
  return n.kind === 'wan' && (!n.address || !!n.gateway);
}

/** The metric its default route ends up with. */
export function routeMetric(n: Net): number {
  return n.metric ?? (n.address ? METRIC_STATIC : METRIC_DHCP);
}

export type Upstream = {
  name: string;
  metric: number;
  /** The metric was set in the configuration, not left to the system. */
  given: boolean;
  /** 1 for the one used first. Networks with the same metric share a rank. */
  rank: number;
  /** Another upstream network has the same metric, so the order between them is chance. */
  tied: boolean;
  /** Whether the router has a default route through it right now. `null`: not known (no live data). */
  route: boolean | null;
  /** It is the one carrying the traffic right now. */
  inUse: boolean;
};

/** The upstream networks in the order they are used, lowest metric first. */
export function upstreams(networks: Net[], live?: Live[] | null): Upstream[] {
  const ways = networks.filter(providesRoute).map(n => ({ n, metric: routeMetric(n) }));
  ways.sort((a, b) => a.metric - b.metric);
  const routes = live ? ways.map(w => live.find(i => i.zone === w.n.name)?.defaultMetric ?? null) : null;
  // Of the routes that are there, the kernel uses the one with the lowest metric.
  let best = -1;
  routes?.forEach((m, i) => { if (m !== null && (best < 0 || m < routes[best]!)) best = i; });
  return ways.map((w, i) => ({
    name: w.n.name,
    metric: w.metric,
    given: w.n.metric != null,
    rank: 1 + ways.findIndex(o => o.metric === w.metric),
    tied: ways.some((o, j) => j !== i && o.metric === w.metric),
    route: routes ? routes[i] !== null : null,
    inUse: i === best,
  }));
}

/** 1st, 2nd, 3rd, 4th … */
export function ordinal(n: number): string {
  const tens = n % 100, ones = n % 10;
  return `${n}${tens >= 11 && tens <= 13 ? 'th' : ones === 1 ? 'st' : ones === 2 ? 'nd' : ones === 3 ? 'rd' : 'th'}`;
}

/** The short mark for an upstream network on the map: its place in the order. Nothing when it is the only one. */
export function upstreamMark(u: Upstream, count: number): string {
  if (count < 2) return '';
  return u.tied ? 'tied' : ordinal(u.rank);
}

/**
 * What the map says under an upstream network's name: its metric, when that
 * says something (there are several, or this one was given a metric of its own).
 * The mark beside the name shows its place and whether it is the one in use.
 */
export function upstreamCaption(u: Upstream, count: number): string {
  return count > 1 || u.given ? `metric ${u.metric}` : '';
}

/** Its state right now in a word or two, for a table: in use, standing by, or no route. Nothing when not known. */
export function upstreamState(u: Upstream, count: number): string {
  if (u.route === false) return 'no route now';
  if (count > 1 && u.inUse) return 'in use now';
  if (count > 1 && u.route) return 'standing by';
  return '';
}

/** The same in a sentence, for a tooltip and for screen readers. */
export function upstreamSentence(u: Upstream, count: number): string {
  if (count < 2) return `${u.name} is the only upstream network (metric ${u.metric}).`;
  const place = u.tied ? `shares metric ${u.metric} with another upstream network, so the order between them is left to chance` : `is used ${ordinal(u.rank)} of ${count} upstream networks (metric ${u.metric}; the lowest goes first)`;
  const now = u.route === false ? ' The router has no route through it right now.' : u.inUse ? ' It is carrying the traffic right now.' : u.route ? ' It is standing by.' : '';
  return `${u.name} ${place}.${now}`;
}

/** What was typed as a metric: a number, `null` for empty (the system's own), or why not. */
export function parseMetric(text: string): { metric: number | null } | { problem: string } {
  const t = text.trim();
  if (!t) return { metric: null };
  if (!/^\d{1,5}$/.test(t) || Number(t) < 1 || Number(t) > 65535) return { problem: 'A metric is a number from 1 to 65535, or empty for the system’s own. Among several upstream networks the lowest is used first.' };
  return { metric: Number(t) };
}

/**
 * A rule names one network, so what is allowed out through one upstream
 * network says nothing about a new one. These are the rules that let traffic
 * out through another upstream network, rewritten for `name`, leaving out any
 * that already has its counterpart.
 */
export function rulesForNewUpstream(cfg: { networks: Net[]; rules: RuleLike[] }, name: string, newId: () => string): RuleLike[] {
  const others = cfg.networks.filter(n => n.kind === 'wan' && n.name !== name).map(n => n.name);
  const same = (a: RuleLike, b: RuleLike) => a.source === b.source && a.action === b.action && JSON.stringify({ ...a, id: '', name: '', destination: '' }) === JSON.stringify({ ...b, id: '', name: '', destination: '' });
  const out: RuleLike[] = [];
  for (const r of cfg.rules) {
    if (!others.includes(r.destination) || others.includes(r.source) || r.source === name || r.destinationHost || r.nat) continue;
    const copy = { ...r, id: newId(), name: `${r.name} (${name})`.slice(0, 100), destination: name };
    if (cfg.rules.some(x => x.destination === name && same(x, copy)) || out.some(x => same(x, copy))) continue;
    out.push(copy);
  }
  return out;
}
