// What the console offers when a local network is added: a new network can reach
// nothing until a rule allows it, and the rule nearly everyone wants next is
// "let it out to the internet". Pure, so it can be tested.

type Net = { name: string; kind: 'wan' | 'lan' };
type RuleLike = { source: string; destination: string; action: string; enabled: boolean; sourceAddress?: string; destinationAddress?: string };
type Cfg = { networks: Net[]; rules: RuleLike[] };

/**
 * The upstream network to offer a rule to, or null when there is nothing to offer:
 * the network is not a local one, there is no upstream network, or a rule already
 * lets the whole network out.
 */
export function internetOffer(cfg: Cfg, name: string): string | null {
  const network = cfg.networks.find(n => n.name === name);
  const wan = cfg.networks.find(n => n.kind === 'wan');
  if (!network || network.kind !== 'lan' || !wan) return null;
  const upstream = (zone: string) => zone === 'Any' || cfg.networks.some(n => n.name === zone && n.kind === 'wan');
  const already = cfg.rules.some(r => r.enabled && r.action === 'Allow' && !r.sourceAddress && !r.destinationAddress && (r.source === name || r.source === 'Any') && upstream(r.destination));
  return already ? null : wan.name;
}

/** The rule itself: connections from the network outwards, any protocol. Replies come back by themselves. */
export function internetRule(name: string, wan: string, id: string) {
  return { id, name: `${name} internet access`.slice(0, 100), source: name, destination: wan, protocol: 'Any' as const, port: 'Any', action: 'Allow' as const, enabled: true };
}
