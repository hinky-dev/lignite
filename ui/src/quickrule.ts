// Making a firewall rule from an address or a name shown somewhere in the console: who is on each
// side, what the rule says, and where among the existing rules it has to sit to have any effect.
// The dialog is in QuickRule.tsx. Pure, so it can be tested.
import type { Host, Rule } from './api';

// ---- addresses ---------------------------------------------------------------------------

const ipv4Parts = (value: string): number[] | null => {
  const parts = value.split('.');
  if (parts.length !== 4 || !parts.every(p => /^\d{1,3}$/.test(p) && Number(p) <= 255 && (p === '0' || !p.startsWith('0')))) return null;
  return parts.map(Number);
};

/** The eight groups of an IPv6 address, or null when it is not one. A zone (`%eth0`) is not accepted. */
function ipv6Groups(value: string): number[] | null {
  if (!value.includes(':') || !/^[0-9A-Fa-f:.]+$/.test(value)) return null;
  let text = value;
  // The last two groups may be written as an IPv4 address.
  const tail = text.match(/(?:^|:)(\d{1,3}(?:\.\d{1,3}){3})$/);
  if (tail) {
    const v4 = ipv4Parts(tail[1]);
    if (!v4) return null;
    text = `${text.slice(0, text.length - tail[1].length)}${((v4[0] << 8) | v4[1]).toString(16)}:${((v4[2] << 8) | v4[3]).toString(16)}`;
  }
  if (text.includes('.')) return null;
  const halves = text.split('::');
  if (halves.length > 2) return null;
  const groups = (half: string) => (half === '' ? [] : half.split(':'));
  const head = groups(halves[0]), rest = halves.length === 2 ? groups(halves[1]) : [];
  if (![...head, ...rest].every(g => /^[0-9A-Fa-f]{1,4}$/.test(g))) return null;
  const missing = 8 - head.length - rest.length;
  if (halves.length === 2 ? missing < 1 : missing !== 0) return null;
  return [...head, ...Array<string>(halves.length === 2 ? missing : 0).fill('0'), ...rest].map(g => parseInt(g, 16));
}

export type Family = 4 | 6;
type Net = { family: Family; value: bigint; bits: number };

/** An address or a network in CIDR form, of either family, as a number and how many of its bits count. */
function parseNet(text: string): Net | null {
  const [address, prefix, ...extra] = text.split('/');
  if (extra.length || (prefix !== undefined && !/^\d{1,3}$/.test(prefix))) return null;
  const v4 = ipv4Parts(address);
  if (v4) {
    const bits = prefix === undefined ? 32 : Number(prefix);
    return bits <= 32 ? { family: 4, value: v4.reduce((n, p) => (n << 8n) | BigInt(p), 0n), bits } : null;
  }
  const v6 = ipv6Groups(address);
  if (!v6) return null;
  const bits = prefix === undefined ? 128 : Number(prefix);
  return bits <= 128 ? { family: 6, value: v6.reduce((n, g) => (n << 16n) | BigInt(g), 0n), bits } : null;
}

/** Whether text is an address or network a rule can name, and of which family. */
export function addressFamily(text: string | null | undefined): Family | null {
  return text ? parseNet(text.trim())?.family ?? null : null;
}

const width = (family: Family) => (family === 4 ? 32 : 128);
const top = (n: Net, bits: number) => (bits === 0 ? 0n : n.value >> BigInt(width(n.family) - bits));

/** Whether everything in `inner` is also in `outer`. */
export function within(inner: string, outer: string): boolean {
  const a = parseNet(inner), b = parseNet(outer);
  return !!a && !!b && a.family === b.family && a.bits >= b.bits && top(a, b.bits) === top(b, b.bits);
}

/** Whether two addresses or networks have any address in common. */
export function addressesMeet(a: string, b: string): boolean {
  return within(a, b) || within(b, a);
}

// ---- which network an address is on --------------------------------------------------------

export type Zone = { name: string; kind: 'wan' | 'lan' | 'vpn' };
/** A local network and the address ranges on it. */
export type Range = { zone: string; net: string };

type Networks = {
  networks: Array<{ name: string; kind: 'wan' | 'lan'; address: string | null }>;
  vpn: { wireguard: Array<{ name: string; address: string }> };
};

/**
 * The address ranges of the local networks: what the configuration gives them, and the public IPv6
 * ranges the router holds on them right now (`live`), which no configuration knows.
 */
export function localRanges(cfg: Networks, live: Array<{ zone: string; kind: string; addresses6?: string[] }> = []): Range[] {
  const out: Range[] = [];
  const network = (address: string, fallback: number) => {
    const n = parseNet(address);
    if (!n) return null;
    const bits = address.includes('/') ? n.bits : fallback;
    const size = width(n.family);
    const base = bits === 0 ? 0n : (n.value >> BigInt(size - bits)) << BigInt(size - bits);
    return n.family === 4
      ? `${[24, 16, 8, 0].map(s => Number((base >> BigInt(s)) & 255n)).join('.')}/${bits}`
      : `${[112, 96, 80, 64, 48, 32, 16, 0].map(s => ((base >> BigInt(s)) & 0xffffn).toString(16)).join(':')}/${bits}`;
  };
  for (const n of cfg.networks) if (n.kind !== 'wan' && n.address) { const net = network(n.address, 32); if (net) out.push({ zone: n.name, net }); }
  for (const t of cfg.vpn.wireguard) { const net = network(t.address, 32); if (net) out.push({ zone: t.name, net }); }
  // A local network's own public IPv6 address stands for the /64 its machines are in.
  for (const i of live) if (i.kind !== 'wan') for (const a of i.addresses6 || []) { const net = network(a, 64); if (net) out.push({ zone: i.zone, net }); }
  return out;
}

/** The local network an address is on, or null for one that is none of ours. */
export function zoneOf(address: string, ranges: Range[]): string | null {
  return ranges.find(r => within(address, r.net))?.zone ?? null;
}

// ---- what a rule is made from ----------------------------------------------------------------

export type Service = { protocol: 'TCP' | 'UDP' | 'ICMP'; port?: number };

/** What the place that shows an address or a name knows about it. */
export type Subject = {
  /** The address the rule is about. */
  address?: string | null;
  /** What it goes by: the name a machine asked for, or the machine's own name. */
  name?: string | null;
  /** The site that name belongs to (`example.com` for `cdn.example.com`). */
  site?: string | null;
  /** The other end of the connection it was seen in, where there was one. */
  peer?: { address?: string | null; name?: string | null } | null;
  /** What the connection was for. */
  service?: Service | null;
  /** `to`: connections were made to the address. `from`: it made them. */
  direction?: 'to' | 'from';
  /** The router's DNS refuses the name today. */
  refused?: boolean;
};

/** One side of a rule: a single address, a whole network, or any network. */
export type End = {
  /** `address` for the one address, else `zone:<name>` as the rule editor has it. */
  id: string;
  label: string;
  zone: string;
  address?: string;
  /** The configured host, or the machine that becomes one, that the address belongs to. */
  host?: string;
};

export type Known = { zones: Zone[]; hosts: Host[]; candidates: Host[]; ranges: Range[] };

const outsideZone = (zones: Zone[]) => zones.find(z => z.kind === 'wan')?.name ?? 'Any';

/** The side of a rule that is one address: the configured host or known machine it belongs to, or just the address. */
export function addressEnd(address: string, name: string | null | undefined, known: Known): End {
  const text = address.trim();
  const host = known.hosts.find(h => h.address === text) ?? known.candidates.find(h => h.address === text);
  if (host) return { id: 'address', label: host.name && host.name !== text ? `${host.name} (${text})` : text, zone: host.zone, address: text, host: host.id };
  const zone = zoneOf(text, known.ranges) ?? outsideZone(known.zones);
  return { id: 'address', label: name && name !== text ? `${text} (${name})` : text, zone, address: text };
}

export const zoneEnd = (zone: Zone | 'Any'): End =>
  zone === 'Any'
    ? { id: 'zone:Any', label: 'Every network', zone: 'Any' }
    : { id: `zone:${zone.name}`, label: zone.kind === 'wan' ? `The internet (${zone.name})` : `Everything on ${zone.name}`, zone: zone.name };

/**
 * Who can be on the other side of a rule about `subject`: the machine it was seen talking to, any
 * one network, or all of them. The first is the one to offer.
 */
export function otherEnds(subject: End, peer: Subject['peer'], known: Known): End[] {
  const ends: End[] = [];
  const peerAddress = peer?.address?.trim();
  const subjectFamily = addressFamily(subject.address);
  // An address of the other family cannot be in the same rule: no connection has one of each.
  if (peerAddress && addressFamily(peerAddress) && addressFamily(peerAddress) === subjectFamily && peerAddress !== subject.address) {
    ends.push({ ...addressEnd(peerAddress, peer?.name, known), id: 'peer' });
  }
  // A machine's own network is left out: what stays on one network never crosses the router.
  const others = known.zones.filter(z => z.name !== subject.zone);
  const subjectOutside = subject.zone === 'Any' || known.zones.find(z => z.name === subject.zone)?.kind === 'wan';
  // For an address out on the internet the networks that matter are the local ones; for a local machine, the internet comes first.
  const sorted = subjectOutside ? others.filter(z => z.kind !== 'wan') : [...others.filter(z => z.kind === 'wan'), ...others.filter(z => z.kind !== 'wan')];
  // The network the other machine is on goes in front of the rest, also when the machine itself cannot be named.
  const peerZone = ends[0]?.zone ?? (peerAddress ? zoneOf(peerAddress, known.ranges) : null);
  ends.push(...[...sorted.filter(z => z.name === peerZone), ...sorted.filter(z => z.name !== peerZone)].map(zoneEnd));
  ends.push(zoneEnd('Any'));
  return ends;
}

export type Choice = { action: Rule['action']; direction: 'to' | 'from'; other: End; service: Service | null; name?: string };

const serviceWords = (s: Service | null) => (!s ? '' : s.protocol === 'ICMP' ? 'ping' : s.port ? `${s.protocol} ${s.port}` : s.protocol);

/** The name a rule gets when nobody types one: `Block Living room TV → 203.0.113.9`. */
export function ruleName(subject: End, choice: Choice): string {
  const [from, to] = choice.direction === 'to' ? [choice.other, subject] : [subject, choice.other];
  const service = serviceWords(choice.service);
  const text = `${choice.action} ${from.label} → ${to.label}${service ? `, ${service}` : ''}`;
  return text.length > 100 ? `${text.slice(0, 99)}…` : text;
}

/** The rule a choice describes. Machines that are not configured hosts yet are named by their map id, for `adoptEndpoints` to settle. */
export function buildRule(subject: End, choice: Choice, id: string): Rule {
  const [from, to] = choice.direction === 'to' ? [choice.other, subject] : [subject, choice.other];
  const s = choice.service;
  const rule: Rule = {
    id, name: (choice.name || '').trim() || ruleName(subject, choice),
    source: from.zone, destination: to.zone,
    protocol: s ? s.protocol : 'Any', port: s && s.protocol !== 'ICMP' && s.port ? String(s.port) : 'Any',
    action: choice.action, enabled: true, log: false,
  };
  if (from.address) rule.sourceAddress = from.address;
  if (to.address) rule.destinationAddress = to.address;
  if (from.host) rule.sourceHost = from.host;
  if (to.host) rule.destinationHost = to.host;
  return rule;
}

/** Why a choice makes no rule worth having, if it does not; and what is worth knowing about one that does. */
export function concerns(rule: Rule, zones: Zone[]): { problem: string; notes: string[] } {
  const notes: string[] = [];
  const a = addressFamily(rule.sourceAddress), b = addressFamily(rule.destinationAddress);
  if (a && b && a !== b) return { problem: 'One side is an IPv4 address and the other an IPv6 one, and no connection has one of each. Choose a whole network for the other side.', notes };
  if (rule.source !== 'Any' && rule.source === rule.destination && zones.find(z => z.name === rule.source)?.kind !== 'wan') {
    notes.push(`Machines on ${rule.source} reach each other directly, not through the router, so this rule will not see their traffic.`);
  }
  return { problem: '', notes };
}

// ---- where the rule goes ---------------------------------------------------------------------

const portRange = (port: string): [number, number] | null => {
  if (port === 'Any') return [1, 65535];
  const [a, b] = port.split('-').map(Number);
  return Number.isFinite(a) ? [a, Number.isFinite(b) ? b : a] : null;
};
const zonesMeet = (a: string, b: string) => a === 'Any' || b === 'Any' || a === b;
const addressMeets = (a: string | undefined, b: string | undefined) => !a || !b || addressesMeet(a, b);
const addressCovers = (wide: string | undefined, narrow: string | undefined) => !wide || (!!narrow && within(narrow, wide));

/** Whether some connection could match both rules. */
export function overlaps(a: Rule, b: Rule): boolean {
  const pa = portRange(a.port), pb = portRange(b.port);
  return zonesMeet(a.source, b.source) && zonesMeet(a.destination, b.destination)
    && (a.protocol === 'Any' || b.protocol === 'Any' || a.protocol === b.protocol)
    && (!pa || !pb || (pa[0] <= pb[1] && pb[0] <= pa[1]))
    && addressMeets(a.sourceAddress, b.sourceAddress) && addressMeets(a.destinationAddress, b.destinationAddress);
}

/** Whether every connection `narrow` matches is matched by `wide` as well. */
export function includes(wide: Rule, narrow: Rule): boolean {
  const pw = portRange(wide.port), pn = portRange(narrow.port);
  return (wide.source === 'Any' || wide.source === narrow.source) && (wide.destination === 'Any' || wide.destination === narrow.destination)
    && (wide.protocol === 'Any' || wide.protocol === narrow.protocol)
    && !!pw && !!pn && pw[0] <= pn[0] && pn[1] <= pw[1]
    && addressCovers(wide.sourceAddress, narrow.sourceAddress) && addressCovers(wide.destinationAddress, narrow.destinationAddress);
}

export type Place = {
  /** Where in the list the rule goes. */
  index: number;
  /** The rule it has to come before to have any effect: one that decides some of the same connections the other way. */
  before?: Rule;
  /** A rule that already does all of what this one would. */
  already?: Rule;
};

/**
 * Rules are read from the top and the first match decides. A rule made for one address is narrower
 * than what is usually there already, so it goes in front of the first rule that would decide any of
 * its connections the other way; with none, at the end.
 */
export function place(rules: Rule[], rule: Rule): Place {
  for (let index = 0; index < rules.length; index++) {
    const other = rules[index];
    if (!other.enabled || !overlaps(other, rule)) continue;
    if (other.action !== rule.action) return { index, before: other };
    if (includes(other, rule)) return { index, already: other };
  }
  return { index: rules.length };
}

// ---- names -----------------------------------------------------------------------------------

const validName = (value: string) => value.length <= 253 && value.includes('.') && value.split('.').every(label => /^[A-Za-z0-9_]([A-Za-z0-9_-]{0,61}[A-Za-z0-9_])?$/.test(label));

/** The names worth offering for a subject: the whole site first, then the one name, when they differ. */
export function nameChoices(subject: Pick<Subject, 'name' | 'site'>): string[] {
  const clean = (v: string | null | undefined) => (v || '').trim().toLowerCase().replace(/\.$/, '');
  // An IPv4 address has dots too, and is no name.
  return [...new Set([clean(subject.site), clean(subject.name)])].filter(n => validName(n) && !ipv4Parts(n));
}

/**
 * The part of a name that stands for the site: `cdn.example.com` is `example.com`. As the router
 * does for the Traffic page: without the full list of public suffixes, it knows the common two-part ones.
 */
export function siteOf(name: string): string {
  const labels = name.split('.');
  if (labels.length <= 2) return name;
  const second = ['co', 'com', 'net', 'org', 'ac', 'gov', 'edu', 'ne', 'or', 'go', 'gob', 'nom', 'mil'];
  const keep = labels[labels.length - 1].length === 2 && second.includes(labels[labels.length - 2]) ? 3 : 2;
  return labels.slice(-keep).join('.');
}

/** What a protocol named in words is to a rule, with the port that was connected to. */
export function serviceOf(protocol: string | number | null | undefined, port?: number | null): Service | null {
  const p = String(protocol ?? '').toUpperCase();
  if (p === 'TCP' || p === '6') return { protocol: 'TCP', port: port || undefined };
  if (p === 'UDP' || p === '17') return { protocol: 'UDP', port: port || undefined };
  if (p === 'ICMP' || p === 'IPV6-ICMP' || p === 'ICMPV6' || p === '1' || p === '58') return { protocol: 'ICMP' };
  return null;
}

const under = (name: string, parent: string) => name === parent || name.endsWith(`.${parent}`);

type Blocking = { enabled: boolean; allow: string[]; deny: string[] };

/**
 * The lists after a name is always blocked or always allowed. A name is taken off the opposite list,
 * and off its own list where a wider entry is being added in its place. `already` names the entry
 * that made the change unnecessary.
 */
export function listName(blocking: Blocking, name: string, list: 'deny' | 'allow'): { allow: string[]; deny: string[]; already: string | null } {
  const other = list === 'deny' ? 'allow' : 'deny';
  const result = { allow: [...blocking.allow], deny: [...blocking.deny], already: null as string | null };
  result[other] = result[other].filter(n => n.toLowerCase() !== name);
  const covering = blocking[list].find(n => under(name, n.toLowerCase()));
  if (covering) return { ...result, already: covering };
  // Blocking covers every name under an entry, so narrower entries are no longer needed. Allowing is by exact parent too.
  result[list] = [...result[list].filter(n => !under(n.toLowerCase(), name)), name];
  return result;
}
