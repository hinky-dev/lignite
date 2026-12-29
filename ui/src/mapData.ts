// What the network map draws, gathered from the draft configuration and from
// what the router observes. Every page that shows the map gets it from here.
import { createEffect, createMemo, createSignal, onCleanup } from 'solid-js';
import type { VpnStatus } from './api';
import { live } from './liveData';
import { hostFromNode, mapNodes, sameNodes } from './map';
import { cfg } from './store';
import { useLive } from './ui';

export function useMap() {
  const devices = useLive('devices');
  // Tunnels are only asked about when there are any.
  const [vpn, setVpn] = createSignal<VpnStatus | null>(null);
  const tunnels = createMemo(() => cfg().vpn.wireguard.length > 0);
  createEffect(() => {
    if (!tunnels()) { setVpn(null); return; }
    onCleanup(live.watch('vpnStatus', update => { if (update.data !== undefined) setVpn(() => update.data as VpnStatus); }));
  });
  // The router sends the device list whenever it changes. The map only takes a new list when it would look different.
  const nodes = createMemo(() => mapNodes(cfg(), devices.data()?.devices || [], vpn(), Date.now() / 1000), undefined, { equals: sameNodes });
  /** Machines on the map that are not configured hosts yet, as the hosts they would become if a rule named them. */
  const candidates = createMemo(() => {
    const dhcp = cfg().networks.filter(n => n.dhcp).map(n => n.name);
    return nodes().flatMap(n => hostFromNode(n, dhcp) || []);
  });
  return { nodes, candidates, devices };
}
