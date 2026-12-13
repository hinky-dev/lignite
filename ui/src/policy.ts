// A deliberately small model of the forwarding policy, used for the instant
// "what would decide this connection?" feedback in the console. The router's
// own validation and the generated nftables ruleset remain the source of truth.
import type { Rule } from './api';
export type { Rule } from './api';

/** A firewall zone: the name of a network or VPN tunnel. */
export type Zone = string;

/** Sample policy used by the test suite. */
export const initialRules: Rule[] = [
  { id: '01', name: 'Trusted internet access', source: 'LAN', destination: 'WAN', protocol: 'Any', port: 'Any', action: 'Allow', enabled: true },
  { id: '02', name: 'Guest web access', source: 'Guest', destination: 'WAN', protocol: 'TCP', port: '443', action: 'Allow', enabled: true },
  { id: '03', name: 'Isolate guest network', source: 'Guest', destination: 'LAN', protocol: 'Any', port: 'Any', action: 'Block', enabled: true },
  { id: '04', name: 'IoT DNS resolution', source: 'IoT', destination: 'WAN', protocol: 'UDP', port: '53', action: 'Allow', enabled: true },
  { id: '05', name: 'Guest admin access', source: 'Guest', destination: 'LAN', protocol: 'TCP', port: '443', action: 'Allow', enabled: true },
];

/** True when every connection matched by `b` is also matched by the enabled rule `a`. */
export function covers(a: Rule, b: Rule) {
  return (
    a.enabled &&
    (a.source === 'Any' || a.source === b.source) &&
    (a.destination === 'Any' || a.destination === b.destination) &&
    (a.protocol === 'Any' || a.protocol === b.protocol) &&
    (a.port === 'Any' || a.port === b.port) &&
    (!a.sourceAddress || a.sourceAddress === b.sourceAddress) &&
    (!a.destinationAddress || a.destinationAddress === b.destinationAddress) &&
    (!a.nat || (a.nat.publicAddress === b.nat?.publicAddress && a.nat.publicPort === b.nat?.publicPort))
  );
}

/** The earlier rule that makes `rules[index]` unreachable, if any. */
export function shadowed(rules: Rule[], index: number) {
  return rules[index].enabled ? rules.slice(0, index).find(r => covers(r, rules[index])) : undefined;
}

/** First rule deciding a zone-to-zone connection, or undefined for the default block. */
export function evaluate(rules: Rule[], source: Zone, destination: Zone, protocol: Rule['protocol'], port: string) {
  return rules.find(r => covers(r, { id: '', name: '', source, destination, protocol, port, action: 'Allow', enabled: true }));
}
