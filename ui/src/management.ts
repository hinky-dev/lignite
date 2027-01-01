// Interfaces that are let in to SSH and the console without being one of
// Lignite's networks. Kept free of imports so it can be tested as it is.

/** The longest name the kernel gives an interface. */
const NAME_MAX = 15;

/** What was typed, as a list of interface names: split at commas and spaces, each name once. */
export function parseInterfaces(text: string): string[] {
  const out: string[] = [];
  for (const part of text.split(/[\s,;]+/)) {
    const name = part.replace(/[^A-Za-z0-9._-]/g, '').slice(0, NAME_MAX);
    if (name && !out.includes(name)) out.push(name);
  }
  return out;
}

/** The list as it is shown in the field. */
export function interfacesText(names: string[] | undefined): string {
  return (names || []).join(', ');
}

/**
 * Why a name cannot be listed: it is already one of the networks here, and
 * access through it is that network's own switch. `null` when it can.
 */
export function interfaceProblem(name: string, networks: { name: string; interface: string; vlan?: number | null }[], tunnels: { interface: string }[] = []): string | null {
  if (name === 'lo') return 'lo is the router talking to itself; it is always let in.';
  const network = networks.find(n => n.interface === name || (n.vlan != null && `${n.interface}.${n.vlan}` === name));
  if (network) return `${name} carries the network ${network.name}. Switch on management access for that network instead.`;
  if (tunnels.some(t => t.interface === name)) return `${name} is a VPN tunnel here. Switch on management access for the tunnel instead.`;
  return null;
}
