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
  if (network) return `${name} is the interface of the network ${network.name}, so it cannot also be listed under "Also let in from these interfaces" on the System page. Take it off that list. To reach SSH and the console through it, tick "Allow this console and SSH from this network" on ${network.name}.`;
  if (tunnels.some(t => t.interface === name)) return `${name} is a VPN tunnel here, so it cannot also be listed under "Also let in from these interfaces" on the System page. Take it off that list. To reach SSH and the console through it, tick "Allow this console and SSH through the tunnel" on the tunnel.`;
  return null;
}

/**
 * An interface on the list that becomes a network's own: access through it is
 * from then on that network's switch, so it leaves the list. `names` are the
 * names the network goes by (its interface, and its VLAN's own name).
 * `moved` is what leaves, `rest` what stays.
 */
export function handOver(list: string[] | undefined, names: string[]): { moved: string[]; rest: string[] } {
  const own = names.map(n => n.trim()).filter(Boolean);
  const moved = (list || []).filter(n => own.includes(n));
  return { moved, rest: (list || []).filter(n => !own.includes(n)) };
}

/** What the network editor says of it, by whether the network's own switch is on. */
export function handOverNote(moved: string[], allowed: boolean): string {
  if (!moved.length) return '';
  const names = moved.join(' and ');
  const start = `${names} ${moved.length === 1 ? 'is' : 'are'} let in for SSH and the console on the System page, under "Also let in from these interfaces". That list is for interfaces that are not a network, so saving takes ${moved.length === 1 ? 'it' : 'them'} off it.`;
  return allowed
    ? `${start} The box above takes over: SSH and the console stay reachable through this network.`
    : `${start} With the box above left empty, SSH and the console can no longer be reached through ${names}.`;
}

/** What is said once it is done. */
export function handOverDone(moved: string[], network: string, allowed: boolean): string {
  if (!moved.length) return '';
  const names = moved.join(' and ');
  return allowed
    ? `${names} came off the System page's list: ${network} now lets SSH and the console in itself.`
    : `${names} came off the System page's list, and ${network} does not let SSH or the console in.`;
}
