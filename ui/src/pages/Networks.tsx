import { createEffect, createMemo, createSignal, For, on, Show } from 'solid-js';
import { ArrowDown, ArrowUp, Globe, Plus, Radar, RotateCcw, X } from 'lucide-solid';
import { api, type Device, type Network } from '../api';
import { cfg, dropZone, ipv6Effects, message, renameZone, selectedNode, selectedZone, setPage, setSelectedNode, setSelectedZone, status, toast, update, zoneReferences, zones } from '../store';
import NetworkMap from '../NetworkMap';
import { useMap } from '../mapData';
import { areaCaption, nodeStatus } from '../map';
import { setEditRequest } from './Firewall';
import { cidrContains, parseCidr, speed } from '../format';
import { addressFrom, deviceStatus, KIND_NAMES, kindName, kindNote, nextSort, portsNote, sortDevices, webLink, type Sort, type SortKey } from '../devices';
import { validCidr, validIPv4 } from '../topology';
import { Field, Modal, Setting, Toggle, toNumber, useLive } from '../ui';
import { ipv6Order, ipv6Part, makeFirst, ordinal } from '../ipv6';
import { internetOffer, internetRule } from '../newnet';
import { parseMetric, rulesForNewUpstream, upstreamCaption, upstreamMark, upstreamState, upstreams } from '../upstreams';
import { RuleLink } from '../QuickRule';
import { handOver, handOverDone, handOverNote } from '../management';
import { apProblem, apStateWords, apSummary, channelLabel, channels, newAccessPoint, newApId, onBand, onChannel, passphraseProblem, radioProblem, widths, type AccessPoint, type WifiBand, type WifiSecurity } from '../wifi';

type Editing = { original: string | null; network: Network; vlan: string; mtu: string; lease: string; metric: string; passphrase: string; busy: boolean };

const blank = (): Network => ({ name: '', kind: 'lan', interface: '', vlan: null, address: '', gateway: null, mtu: null, dhcp: null, management: false, ping: true, ipv6: true });

export default function Networks() {
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [error, setError] = createSignal('');
  const nics = useLive('interfaces');
  const map = useMap();
  const devices = map.devices;
  const [mapReset, setMapReset] = createSignal(0);
  /** When a wake signal was last sent to a machine (Unix seconds), by MAC. */
  const [wakeSent, setWakeSent] = createSignal<Record<string, number>>({});
  const [scanning, setScanning] = createSignal(false);
  const [sort, setSort] = createSignal<Sort>(null);
  const [looking, setLooking] = createSignal(false);
  /** A local network just added, and the upstream network a rule could let it reach. */
  const [offer, setOffer] = createSignal<{ network: string; wan: string } | null>(null);
  const [upstreamOffer, setUpstreamOffer] = createSignal<string | null>(null);
  /** Draft networks carried by a hardware port, tagged ones marked with their VLAN id. */
  const usedBy = (port: string) => cfg().networks.filter(n => n.interface === port);
  const openOn = (port: string) => {
    open(null);
    patch({ interface: port });
  };
  const live = (zone: string) => status()?.interfaces.find(i => i.zone === zone);
  // The upstream networks in the order they are used, and which one is carrying the traffic now.
  const ways = createMemo(() => upstreams(cfg().networks, status()?.interfaces));
  const wireless = (name: string) => !!nics.data()?.interfaces.find(i => i.name === name.trim())?.wireless;
  // The router's radios and access points, and which access points have a passphrase stored there.
  const wifi = useLive('wifiStatus');
  // An interface the router does not have right now may be a radio that is unplugged; one it has and knows as cabled is not.
  const mayBeRadio = (name: string) => !!name.trim() && (wireless(name) || !nics.data()?.interfaces.some(i => i.name === name.trim()));
  const radioOf = (name: string) => wifi.data()?.radios.find(r => r.interface === name.trim()) ?? null;
  const [justStored, setJustStored] = createSignal<string[]>([]);
  const hasPassphrase = (id: string) => !!wifi.data()?.stored.includes(id) || justStored().includes(id);
  const apIds = () => cfg().networks.flatMap(n => (n.accessPoint ? [n.accessPoint.id] : []));
  const apLive = (n: Network) => wifi.data()?.accessPoints.find(a => a.network === n.name && a.id === n.accessPoint?.id);
  // Mirrors the router: Linux interface names stop at 15 characters, so a VLAN on a long parent name is vlan<id>.
  const ifname = (n: Network) => (!n.vlan ? n.interface : `${n.interface}.${n.vlan}`.length <= 15 ? `${n.interface}.${n.vlan}` : `vlan${n.vlan}`);
  const open = (n: Network | null) => {
    const network = structuredClone(n || blank());
    setEditing({ original: n?.name ?? null, network, vlan: network.vlan ? String(network.vlan) : '', mtu: network.mtu ? String(network.mtu) : '', lease: String(network.dhcp?.leaseHours ?? 12), metric: network.metric ? String(network.metric) : '', passphrase: '', busy: false });
    setError('');
  };
  const patch = (p: Partial<Network>) => setEditing({ ...editing()!, network: { ...editing()!.network, ...p } });
  const patchAp = (p: Partial<AccessPoint>) => patch({ accessPoint: { ...editing()!.network.accessPoint!, ...p } });
  // A local network on a radio is a Wi-Fi network of the router's own: choosing a Wi-Fi interface starts one, with settings to look over.
  const startAp = () => patch({ accessPoint: newAccessPoint(newApId(apIds()), editing()!.network.name, wifi.data()?.country, radioOf(editing()!.network.interface)) });
  createEffect(on(() => { const s = editing(); return !!s && s.network.kind === 'lan' && wireless(s.network.interface); }, (now, before) => {
    if (now && !before && editing() && !editing()!.network.accessPoint) startAp();
  }));
  // The interfaces on the System page's list ("Also let in from these interfaces") that the network being edited takes for itself.
  const moving = createMemo(() => {
    const state = editing();
    if (!state) return [];
    const port = state.network.interface.trim();
    const vlan = toNumber(state.vlan);
    return handOver(cfg().system.managementInterfaces, [port, ...(port && vlan ? [ifname({ ...state.network, interface: port, vlan })] : [])]).moved;
  });
  // Access through such an interface carries over: the network's own switch is ticked when the interface is chosen, and can be cleared again.
  createEffect(on(() => moving().join(' '), (now, before) => {
    if (now && !before && editing() && !editing()!.network.management) patch({ management: true });
  }));

  function suggestPool(address: string | null) {
    const c = parseCidr(address);
    if (!c || c.prefix > 24) return { start: '', end: '', leaseHours: 12 };
    const base = address!.split('/')[0].split('.').slice(0, 3).join('.');
    return { start: `${base}.100`, end: `${base}.249`, leaseHours: 12 };
  }

  async function save(e: SubmitEvent) {
    e.preventDefault();
    const state = editing()!;
    if (state.busy) return;
    const n: Network = { ...state.network, name: state.network.name.trim(), interface: state.network.interface.trim() };
    const others = cfg().networks.filter(x => x.name !== state.original);
    if (!/^[A-Za-z][A-Za-z0-9_-]{0,23}$/.test(n.name) || n.name.toLowerCase() === 'any') return setError('Name the network with a letter followed by letters, digits, - or _ (24 characters at most). “Any” is reserved.');
    if (others.some(x => x.name === n.name) || cfg().vpn.wireguard.some(t => t.name === n.name)) return setError('Another network or VPN tunnel already uses this name.');
    if (!/^[A-Za-z0-9._-]{1,15}$/.test(n.interface)) return setError('Choose the physical interface this network uses.');
    if (state.vlan.trim()) {
      const vlan = toNumber(state.vlan);
      if (vlan === null || vlan < 1 || vlan > 4094) return setError('VLAN id must be between 1 and 4094, or empty for untagged.');
      n.vlan = vlan;
    } else n.vlan = null;
    if (ifname(n).length > 15) return setError(`The interface name ${ifname(n)} is longer than the 15 characters Linux allows.`);
    if (others.some(x => ifname(x) === ifname(n))) return setError(`Another network already uses ${ifname(n)}. Give this one a different VLAN id or interface.`);
    n.address = n.address?.trim() || null;
    if (n.address && !validCidr(n.address)) return setError('Enter the router address with its prefix length, such as 192.168.10.1/24.');
    if (!n.address && n.kind === 'lan') return setError('A local network needs a router address, such as 192.168.10.1/24.');
    n.gateway = n.kind === 'wan' && n.address ? n.gateway?.trim() || null : null;
    if (n.gateway && !validIPv4(n.gateway)) return setError('The gateway must be an IPv4 address.');
    if (state.mtu.trim()) {
      const mtu = toNumber(state.mtu);
      if (mtu === null || mtu < 576 || mtu > 9216) return setError('MTU must be between 576 and 9216, or empty for the default.');
      n.mtu = mtu;
    } else n.mtu = null;
    if (n.kind === 'wan') n.dhcp = null;
    // A place among the upstream networks is only for an upstream network.
    delete n.metric;
    if (n.kind === 'wan') {
      const metric = parseMetric(state.metric);
      if ('problem' in metric) return setError(metric.problem);
      if (metric.metric !== null) n.metric = metric.metric;
    }
    // An access point is a local network on a radio of its own; its passphrase goes to the router, never into the draft.
    if (n.kind !== 'lan') delete n.accessPoint;
    if (wireless(n.interface) && n.kind === 'lan' && !n.accessPoint) return setError(`${n.interface} is a Wi-Fi interface. A local network on it has to be a Wi-Fi access point: tick “Offer this network as Wi-Fi”. To join someone else’s Wi-Fi network with it instead, make it an upstream network.`);
    if (n.accessPoint) {
      const ap: AccessPoint = { ...n.accessPoint, ssid: n.accessPoint.ssid.trim(), country: n.accessPoint.country.trim().toUpperCase() };
      n.accessPoint = ap;
      if (n.vlan) return setError('A Wi-Fi access point has no VLANs: the devices that join are all on this one network.');
      if (!/^[A-Za-z0-9_]+$/.test(n.interface)) return setError(`An access point’s interface is named with letters, digits and _ only; ${n.interface} has something else in it.`);
      const problem = apProblem(ap) || radioProblem(ap, radioOf(n.interface));
      if (problem) return setError(problem);
      if (ap.security === 'wpa2' && (state.passphrase || !hasPassphrase(ap.id))) {
        const bad = passphraseProblem(state.passphrase);
        if (bad) return setError(bad);
      }
    }
    if (n.dhcp) {
      const lease = toNumber(state.lease);
      if (!validIPv4(n.dhcp.start) || !validIPv4(n.dhcp.end)) return setError('Enter the first and last address of the DHCP pool.');
      if (!cidrContains(n.address, n.dhcp.start) || !cidrContains(n.address, n.dhcp.end)) return setError('The DHCP pool must lie inside this network’s subnet.');
      if (lease === null || lease < 1 || lease > 8760) return setError('Lease time must be between 1 and 8760 hours.');
      n.dhcp = { start: n.dhcp.start.trim(), end: n.dhcp.end.trim(), leaseHours: lease };
    }
    if (n.accessPoint && n.accessPoint.security === 'wpa2' && state.passphrase) {
      setEditing({ ...state, busy: true });
      try {
        await api.wifiSetPassphrase(n.accessPoint.id, state.passphrase);
        setJustStored([...justStored(), n.accessPoint.id]);
      } catch (err) {
        setEditing({ ...state, busy: false, passphrase: '' });
        return setError(`The router did not store the passphrase: ${message(err)}`);
      }
    }
    // An interface that was let in without being a network is one now: it leaves that list, and the network's own switch decides.
    const handed = handOver(cfg().system.managementInterfaces, [n.interface, ifname(n)]);
    update(c => {
      const index = c.networks.findIndex(x => x.name === state.original);
      if (index >= 0) { c.networks[index] = n; renameZone(c, state.original!, n.name); } else c.networks.push(n);
      if (handed.moved.length) {
        if (handed.rest.length) c.system.managementInterfaces = handed.rest; else delete c.system.managementInterfaces;
      }
    });
    setEditing(null);
    if (handed.moved.length) toast(handOverDone(handed.moved, n.name, n.management));
    // A new network can reach nothing until a rule allows it. Say so now, and offer the usual one.
    if (!state.original) {
      const wan = internetOffer(cfg(), n.name);
      if (wan) setOffer({ network: n.name, wan });
      // A new upstream network carries nothing until rules name it: offer the ones the other upstream has.
      if (n.kind === 'wan' && rulesForNewUpstream(cfg(), n.name, () => '').length) setUpstreamOffer(n.name);
    }
  }

  const copies = (name: string) => rulesForNewUpstream(cfg(), name, () => crypto.randomUUID());
  function addUpstreamRules() {
    const name = upstreamOffer()!;
    const rules = copies(name);
    update(c => { c.rules.push(...(rules as typeof c.rules)); });
    setUpstreamOffer(null);
    toast(`${rules.length} ${rules.length === 1 ? 'rule now names' : 'rules now name'} ${name} too. They are on the Firewall page.`);
  }

  function addInternetRule() {
    const o = offer()!;
    update(c => { c.rules.push(internetRule(o.network, o.wan, crypto.randomUUID())); });
    setOffer(null);
    toast(`${o.network} can reach the internet once you apply. The rule is on the Firewall page.`);
  }

  function remove() {
    const name = editing()!.original!;
    const reasons = zoneReferences(cfg(), name);
    if (reasons.length) return setError(`${name} is still used by ${reasons.join(' and ')}. Remove or move those first.`);
    update(c => { c.networks = c.networks.filter(x => x.name !== name); dropZone(c, name); });
    setEditing(null);
  }

  const locals = () => cfg().networks.filter(n => n.kind === 'lan');
  const shortTime = (time: number) => new Date(time * 1000).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  const label = (d: Device) => d.name || d.address || d.mac;
  const hostFor = (d: Device) => cfg().hosts.find(h => h.mac?.toLowerCase() === d.mac);
  function makeStatic(d: Device) {
    const zone = d.zone && cfg().networks.some(n => n.name === d.zone) ? d.zone : cfg().networks.find(n => cidrContains(n.address, d.address || ''))?.name;
    if (!zone || !d.address) return toast('This device is not on a configured network.');
    const address = d.address;
    update(c => {
      const sameAddress = c.hosts.find(h => h.address === address);
      if (sameAddress) { sameAddress.mac = d.mac; return; }
      c.hosts.push({ id: crypto.randomUUID(), name: d.name || address, address, zone, mac: d.mac, position: [0, 0, 0] });
    });
    toast(`${label(d)} will always get ${address} once you apply.`);
  }

  /** Sends the wake signal; true when the router accepted the request. */
  async function wake(mac: string, name: string, network?: string) {
    try {
      const r = await api.wakeDevice(mac, network);
      setWakeSent({ ...wakeSent(), [r.mac]: Date.now() / 1000 });
      toast(r.sent ? `Wake signal sent to ${name} on ${r.networks.join(', ')}. It can take a minute to show as online.` : 'Demo mode: no wake signal was sent.');
      void devices.refresh();
      return true;
    } catch (e) {
      toast(`Could not send the wake signal: ${message(e)}`);
      return false;
    }
  }

  async function scan() {
    if (scanning()) return;
    setScanning(true);
    try {
      const r = await api.scanDevices();
      const skipped = r.skipped.length ? ` ${r.skipped.join(', ')} ${r.skipped.length === 1 ? 'was' : 'were'} skipped: more than 254 addresses.` : '';
      toast(r.asked ? `Scan of ${r.networks.join(', ')} finished: ${r.online} ${r.online === 1 ? 'machine is' : 'machines are'} online.${skipped}` : 'Demo mode: nothing was scanned.');
      await devices.refresh();
    } catch (e) {
      toast(`Scan failed: ${message(e)}`);
    } finally {
      setScanning(false);
    }
  }

  async function findPages() {
    if (looking()) return;
    setLooking(true);
    try {
      const r = await api.checkPorts();
      await devices.refresh();
      const found = (devices.data()?.devices || []).filter(d => d.ports?.length).length;
      toast(r.checked ? `Looked at ${r.checked} ${r.checked === 1 ? 'machine' : 'machines'} that ${r.checked === 1 ? 'is' : 'are'} online: ${found} ${found === 1 ? 'has' : 'have'} a web page.` : 'No machine is online to look at.');
    } catch (e) {
      toast(`Could not look for web pages: ${message(e)}`);
    } finally {
      setLooking(false);
    }
  }

  /** Says what a machine is; an empty choice has the router work it out again. */
  async function setKind(d: Device, kind: string) {
    try {
      await api.setDeviceKind(d.mac, kind || null);
      await devices.refresh();
      toast(kind ? `${label(d)} is now listed as: ${kindName(kind).toLowerCase()}.` : `The router works out again what ${label(d)} is.`);
    } catch (e) {
      toast(message(e));
    }
  }

  async function forget(d: Device) {
    try {
      await api.forgetDevice(d.mac);
      await devices.refresh();
      toast(`${label(d)} was removed from the list. It will reappear if it is seen on the network again.`);
    } catch (e) {
      toast(message(e));
    }
  }

  // What is picked on the map: a network narrows the device list to it, a device is pointed out in the list.
  const pickedNode = () => map.nodes().find(n => n.id === selectedNode());
  const pickedNetwork = () => cfg().networks.find(n => n.name === selectedZone());
  const nodeOf = (d: Device) => map.nodes().find(n => n.mac === d.mac.toLowerCase());
  const listed = createMemo(() => (devices.data()?.devices || []).filter(d => !selectedZone() || d.zone === selectedZone()));
  function chooseOnMap(id: string) {
    if (id === 'zone:Any') return;
    if (id.startsWith('zone:')) { setSelectedNode(null); setSelectedZone(selectedZone() === id.slice(5) ? null : id.slice(5)); return; }
    setSelectedZone(null);
    setSelectedNode(selectedNode() === id ? null : id);
  }
  const showInList = (mac: string) => document.querySelector(`tr[data-mac="${mac}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'center' });

  const header = (key: SortKey, title: string) => (
    <th aria-sort={sort()?.key === key ? (sort()!.descending ? 'descending' : 'ascending') : 'none'}>
      <button class="sort-header" classList={{ active: sort()?.key === key }} title={`Sort by ${title.toLowerCase()}`} onClick={() => setSort(nextSort(sort(), key))}>
        {title}<Show when={sort()?.key === key}>{sort()!.descending ? <ArrowDown size={10} /> : <ArrowUp size={10} />}</Show>
      </button>
    </th>
  );

  return (
    <>
      <section class="network-panel">
        <div class="panel-header">
          <div><h2>Network map<span class="tiny-tag">3D VIEW</span></h2><p>Areas are your networks, shapes are the devices the router has seen on them, lines are firewall rules</p></div>
          <button class="icon-button dark" aria-label="Reset map view" onClick={() => setMapReset(v => v + 1)}><RotateCcw size={16} /></button>
        </div>
        <div class="scene-wrap tall">
          <NetworkMap zones={zones()} nodes={map.nodes()} rules={cfg().rules} routerName={cfg().system.hostname} reset={mapReset()} caption="LIVE DEVICES · DRAFT RULES"
            selected={pickedNode()?.id || (selectedZone() ? `zone:${selectedZone()}` : null)} onEndpoint={chooseOnMap}
            onRule={r => { setEditRequest({ ...r }); setPage('Firewall'); }} />
        </div>
        <div class="zone-bar map-picked">
          <Show when={pickedNode()}>
            {n => <><span><b>{n().name}</b>{[n().address, n().mac, n().vendor, n().zone, nodeStatus(n(), Date.now() / 1000)].filter(Boolean).join(' · ')}</span>
              <Show when={n().mac && devices.data()?.devices.some(d => d.mac.toLowerCase() === n().mac)}><button onClick={() => showInList(n().mac!)}>Show in the device list</button></Show></>}
          </Show>
          <Show when={!pickedNode() && selectedZone()}>
            <span><b>{selectedZone()}</b>{[pickedNetwork()?.address || (pickedNetwork() ? 'address from upstream' : null), areaCaption(zones().find(z => z.name === selectedZone())?.kind || 'lan', map.nodes().filter(n => n.zone === selectedZone()))].filter(Boolean).join(' · ')} · the device list below shows only this network</span>
            <Show when={pickedNetwork()}>{n => <button onClick={() => open(n())}>Edit network</button>}</Show>
          </Show>
          <Show when={!pickedNode() && !selectedZone()}><span>Select a network to edit it and list its devices, or a device to find it in the list below.</span></Show>
          <Show when={pickedNode() || selectedZone()}><button class="clear-zone" onClick={() => { setSelectedZone(null); setSelectedNode(null); }} aria-label="Clear selection"><X size={14} /></button></Show>
        </div>
      </section>
      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Networks</h2><span class="count-badge">{cfg().networks.length}</span></div><button class="button primary" onClick={() => open(null)}><Plus size={14} />Add network</button></div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>NAME</th><th>KIND</th><th>INTERFACE</th><th>ROUTER ADDRESS</th><th>DHCP SERVER</th><th>ACCESS</th><th>LINK</th><th /></tr></thead>
            <tbody>
              <For each={cfg().networks}>
                {n => (
                  <tr>
                    <td><button class="rule-name" onClick={() => open(n)}>{n.name}</button></td>
                    <td><span class="zone-chip">{n.kind === 'wan' ? 'Upstream (WAN)' : 'Local'}</span><Show when={ways().find(u => u.name === n.name)}>{u => <small class="host-address">{[upstreamMark(u(), ways().length), upstreamCaption(u(), ways().length), upstreamState(u(), ways().length)].filter(Boolean).join(' · ')}</small>}</Show></td>
                    <td><code>{ifname(n)}</code><Show when={n.vlan}><small class="host-address">VLAN {n.vlan} on {n.interface}</small></Show><Show when={n.accessPoint}>{ap => <small class="host-address">{apSummary(ap())} · {apStateWords(apLive(n)?.state, apLive(n)?.stations).text}</small>}</Show></td>
                    <td><code>{n.address || 'DHCP client'}</code><small class="host-address">{live(n.name)?.addresses[0] && live(n.name)!.addresses[0] !== n.address ? `now ${live(n.name)!.addresses[0]}` : n.gateway ? `gateway ${n.gateway}` : ''}</small><Show when={live(n.name)?.addresses6?.[0]}><small class="host-address">{live(n.name)!.addresses6[0]}</small></Show></td>
                    <td>{n.dhcp ? <><code>{n.dhcp.start} – {n.dhcp.end}</code><small class="host-address">{n.dhcp.leaseHours} h leases</small></> : <span class="muted-note">Off</span>}</td>
                    <td>{[n.management && 'Console & SSH', n.ping && 'Ping'].filter(Boolean).join(' · ') || <span class="muted-note">None</span>}</td>
                    <td><Show when={live(n.name)} fallback={<span class="muted-note">—</span>}><span class="up-badge" classList={{ down: !live(n.name)!.up }}>{live(n.name)!.up ? 'Up' : live(n.name)!.present ? 'Down' : 'Missing'}</span> <span class="link-speed">{speed(live(n.name)!.speedMbps)}</span></Show></td>
                    <td><button class="text-button" onClick={() => open(n)}>Edit</button></td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
          <Show when={!cfg().networks.length}><div class="empty">No networks yet. Add an upstream (WAN) network and at least one local network.</div></Show>
        </div>
        <div class="table-footer"><span>Each network is also a firewall zone. VLAN networks share a physical interface with an 802.1Q tag.</span></div>
      </section>

      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>IPv6</h2><span class="tiny-tag">{cfg().ipv6.enabled ? 'ON' : 'OFF'}</span></div><Toggle label="IPv6" checked={cfg().ipv6.enabled} onChange={v => update(c => { c.ipv6.enabled = v; })} /></div>
        <Show when={cfg().ipv6.enabled} fallback={<div class="table-footer"><span>Off: the router and its networks use IPv4 only. Turning it on asks your provider for IPv6 addresses and hands them on to your local networks.</span></div>}>
          <Show when={ipv6Effects().ipv6Off}><div class="connection-warning ipv6-note">{ipv6Effects().ipv6Off}</div></Show>
          <div class="table-scroll">
            <table>
              <thead><tr><th>NETWORK</th><th>IPV6</th><th>IN LINE FOR A BLOCK</th><th>ADDRESS NOW</th></tr></thead>
              <tbody>
                <For each={cfg().networks}>
                  {n => {
                    const part = () => ipv6Part(cfg(), n, ipv6Effects());
                    const now = () => live(n.name)?.addresses6?.[0];
                    // Where this network stands when the provider's block is shared out; 0 when it has no place.
                    const place = () => ipv6Order(cfg(), cfg().networks, ipv6Effects()).indexOf(n.name) + 1;
                    return (
                      <tr>
                        <td><span class="rule-name">{n.name}</span></td>
                        <td>{part().takes ? <span class="up-badge">{part().text}</span> : <span class="muted-note">{part().text}</span>}</td>
                        <td>
                          <Show when={place() > 0} fallback={<span class="muted-note">—</span>}>
                            <span class="rule-name">{ordinal(place())}</span>
                            <Show when={place() > 1}><button class="text-button make-first" title={`Give ${n.name} the first block from the provider`} onClick={() => update(c => { c.ipv6.order = makeFirst(c, c.networks, n.name, ipv6Effects()); })}>Make first</button></Show>
                          </Show>
                        </td>
                        <td>{now() ? <code>{now()}</code> : <span class="muted-note">{part().takes ? (n.kind === 'wan' ? 'Nothing from the provider yet' : 'No addresses to hand on yet') : '—'}</span>}</td>
                      </tr>
                    );
                  }}
                </For>
              </tbody>
            </table>
          </div>
          <div class="table-footer"><span>Devices on a network with IPv6 get public addresses, with no address translation in front of them. The firewall decides what reaches them, exactly as for IPv4: nothing from the internet gets in unless one of your rules allows it, and Review &amp; apply warns about any rule that does. Each local network needs its own block of addresses from the provider, handed out in the order shown; if the provider gives only one, the network marked 1st gets it. Make first changes which that is. Port forwards remain IPv4 only.</span></div>
        </Show>
      </section>

      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Hardware interfaces</h2><span class="count-badge">{nics.data()?.interfaces.length ?? 0}</span></div><span class="tiny-tag">OBSERVED</span></div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>INTERFACE</th><th>DRIVER</th><th>MAC</th><th>LINK</th><th>USED BY</th><th /></tr></thead>
            <tbody>
              <For each={nics.data()?.interfaces || []}>
                {nic => (
                  <tr>
                    <td><code>{nic.name}</code></td>
                    <td>{nic.driver || <span class="muted-note">—</span>}</td>
                    <td><code>{nic.mac || '—'}</code></td>
                    <td>
                      <Show when={nic.up} fallback={<span class="muted-note">{nic.enabled ? 'No link (check cable or module)' : usedBy(nic.name).length ? 'Starts after you apply' : 'Not in use'}</span>}>
                        <span class="up-badge">up</span><span class="link-speed">{speed(nic.speedMbps)}</span>
                      </Show>
                    </td>
                    <td>
                      <Show when={usedBy(nic.name).length} fallback={<span class="muted-note">Unassigned</span>}>
                        <For each={usedBy(nic.name)}>{n => <span class="zone-chip">{n.name}{n.vlan ? ` · VLAN ${n.vlan}` : ''}</span>}</For>
                      </Show>
                    </td>
                    <td><button class="text-button" onClick={() => openOn(nic.name)}>Add network here</button></td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
          <Show when={nics.error()}><div class="empty">The router's interface list is unavailable: {nics.error()}</div></Show>
          <Show when={!nics.error() && nics.data() && !nics.data()!.interfaces.length}><div class="empty">The router reports no hardware network interfaces.</div></Show>
        </div>
        <div class="table-footer"><span>Every network port the router's hardware has, whether or not a network uses it. To move a network to another port, edit the network and pick the port.</span></div>
      </section>

      <section class="surface rule-surface">
        <div class="section-title">
          <div class="rule-title"><h2>Devices</h2><span class="count-badge">{listed().length}</span>
            <Show when={selectedZone()}><span class="zone-chip filter-chip">{selectedZone()}<button aria-label="Show devices on every network" onClick={() => setSelectedZone(null)}><X size={10} /></button></span></Show>
          </div>
          <div class="title-actions">
            <button class="button" disabled={looking() || !devices.data()?.devices.some(d => d.online)} title={`Try the usual web ports (${(devices.data()?.webPorts || []).join(', ')}) on every machine that is online`} onClick={findPages}><Globe size={14} />{looking() ? 'Looking…' : 'Find web pages'}</button>
            <button class="button" disabled={scanning() || !locals().length} onClick={scan}><Radar size={14} />{scanning() ? 'Scanning…' : locals().length > 1 ? 'Scan networks' : 'Scan network'}</button>
          </div>
        </div>
        <div class="table-scroll">
          <table>
            <thead><tr>{header('name', 'DEVICE')}<th>KIND</th>{header('address', 'ADDRESS · MAC')}{header('network', 'NETWORK')}{header('status', 'STATUS')}<th>WEB PAGES</th><th>ADDRESS FROM</th><th /></tr></thead>
            <tbody>
              <For each={sortDevices(listed(), sort())}>
                {d => {
                  const state = () => deviceStatus(d, Date.now() / 1000, devices.data()?.settled ?? false, wakeSent()[d.mac]);
                  return (
                    <tr data-mac={d.mac.toLowerCase()} classList={{ 'picked-row': !!pickedNode()?.mac && pickedNode()!.mac === d.mac.toLowerCase() }}>
                      <td><button class="rule-name" title="Point this device out on the map" disabled={!nodeOf(d)} onClick={() => { const n = nodeOf(d); if (n) { setSelectedZone(null); setSelectedNode(n.id); } }}>{d.name || 'Unnamed device'}</button><Show when={d.vendor}><small class="host-address">{d.vendor}</small></Show></td>
                      <td>
                        <select class="kind-select" classList={{ unknown: !d.kind }} aria-label={`What ${label(d)} is`} title={d.clues.length ? d.clues.join('\n') : 'This device has not said anything about itself that the router heard.'} value={d.label || ''} onChange={e => setKind(d, e.currentTarget.value)}>
                          <option value="">{d.label ? 'Work it out again' : kindName(d.kind)}</option>
                          <For each={Object.entries(KIND_NAMES)}>{([id, name]) => <option value={id}>{name}</option>}</For>
                        </select>
                        <Show when={kindNote(d)}><small class="host-address">{kindNote(d)}</small></Show>
                      </td>
                      <td><code>{d.address || '—'}</code><RuleLink subject={{ address: d.address, name: d.name, direction: 'from' }} /><small class="host-address">{d.mac}</small></td>
                      <td>{d.zone ? <span class="zone-chip">{d.zone}</span> : <span class="muted-note">—</span>}</td>
                      <td><span class="up-badge" classList={{ down: state().tone === 'down', pending: state().tone === 'pending' }}>{state().text}</span></td>
                      <td>
                        <Show when={d.ports?.length} fallback={<span class="muted-note">{portsNote(d)}</span>}>
                          <span class="port-links">
                            <For each={d.ports!}>{port => {
                              const link = webLink(d.address, port);
                              return link ? <a class="port-link" href={link.href} target="_blank" rel="noopener noreferrer" title={`Open ${link.href} in a new tab`}>{link.label}</a> : null;
                            }}</For>
                          </span>
                        </Show>
                      </td>
                      <td>{addressFrom(d)}<Show when={d.addressing === 'dhcp' && d.leaseExpires}><small class="host-address">until {shortTime(d.leaseExpires!)}</small></Show></td>
                      <td class="row-actions">
                        <button class="text-button" title={`Send a wake signal to ${label(d)}`} onClick={() => wake(d.mac, label(d), d.zone || undefined)}>Wake-on-LAN</button>
                        <Show when={d.addressing === 'dhcp' && d.address && !hostFor(d)}><button class="text-button" onClick={() => makeStatic(d)}>Make static</button></Show>
                        <Show when={d.remembered && !d.online && d.addressing !== 'reserved'}><button class="text-button" onClick={() => forget(d)}>Forget</button></Show>
                      </td>
                    </tr>
                  );
                }}
              </For>
            </tbody>
          </table>
          <Show when={devices.error()}><div class="empty">The device list is unavailable: {devices.error()}</div></Show>
          <Show when={!devices.error() && !listed().length}><div class="empty">{!devices.data() ? 'Loading…' : devices.data()!.devices.length ? `The router has not seen any machines on ${selectedZone()}.` : 'The router has not seen any machines on its local networks yet. Scan a network to look for them.'}</div></Show>
        </div>
        <div class="devices-setting">
          <Setting title="Tell devices apart by what they say" note="With this on, the router listens to what devices say about themselves: what they ask for when they request an address, and what they announce on the network (Bonjour and UPnP), often down to the model. It probes nothing. It lets those announcements in from your local networks, asks for them once when you scan, and reads the one description page a UPnP device points to. With it off, the kind is a guess from the name and the vendor. What you choose yourself is always kept.">
            <Toggle label="Tell devices apart by what they say" checked={!!cfg().devices?.identify} onChange={v => update(c => { c.devices = { ...c.devices, identify: v }; })} />
          </Setting>
        </div>
        <div class="table-footer"><span>Every machine the router has seen on its local networks, however it got its address. Machines that are off stay listed so they can be woken; click a column heading to sort. Scan looks on every local network for machines that are on but have not talked to the router. Find web pages has the router try the usual web ports on each machine that is online and links to the ones that answer; the links open in a new tab and only work from a network your firewall rules let reach that machine. Wake-on-LAN only works for a machine that has it switched on in its own settings and is connected by cable to the same network. To list a machine the router has never seen, add it as a host with its MAC address on the Firewall page.</span></div>
      </section>

      <Show when={upstreamOffer()}>
        {name => (
          <Modal title={`Let the same traffic out through ${name()}?`} onClose={() => setUpstreamOffer(null)} intro={`${name()} is in your draft as another upstream network. A firewall rule names one network, so the rules that let your networks out today do not cover it.`}>
            <p>This adds a copy of each of these rules to your draft, with <b>{name()}</b> as its destination:</p>
            <ul class="plain-list"><For each={copies(name())}>{r => <li><b>{r.name.replace(` (${name()})`, '')}</b> <span class="muted-note">{r.source} → {name()}, {r.action.toLowerCase()}</span></li>}</For></ul>
            <p class="muted-note">Say no to leave {name()} closed for now, or to write narrower rules yourself on the Firewall page. Until a rule names it, nothing is routed out through {name()}, even when it is the only upstream that is up.</p>
            <div class="modal-actions"><button class="button" onClick={() => setUpstreamOffer(null)}>Not now</button><button class="button primary" onClick={addUpstreamRules}>Add the rules</button></div>
          </Modal>
        )}
      </Show>

      <Show when={offer()}>
        {o => (
          <Modal title={`Let ${o().network} reach the internet?`} onClose={() => setOffer(null)} intro={`${o().network} is in your draft. A new network cannot reach anything until a firewall rule allows it.`}>
            <p>This adds a rule to your draft that lets devices on <b>{o().network}</b> open connections to <b>{o().wan}</b>. Answers come back by themselves; nothing on the internet can connect inward.</p>
            <p class="muted-note">Say no to keep {o().network} cut off for now, or to write narrower rules yourself on the Firewall page. Reaching your other local networks is a separate rule either way.</p>
            <div class="modal-actions"><button class="button" onClick={() => setOffer(null)}>Not now</button><button class="button primary" onClick={addInternetRule}>Add the rule</button></div>
          </Modal>
        )}
      </Show>

      <Show when={editing()}>
        {state => (
          <Modal title={state().original ? `Edit ${state().original}` : 'Add network'} wide onClose={() => setEditing(null)} intro="Changes stay in your draft until you review and apply them.">
            <form onSubmit={save}>
              <div class="form-grid">
                <label>Name<input required maxlength={24} placeholder="e.g. Guest" value={state().network.name} onInput={e => patch({ name: e.currentTarget.value })} /></label>
                <label>Kind<select value={state().network.kind} onChange={e => patch({ kind: e.currentTarget.value as Network['kind'], ...(e.currentTarget.value === 'wan' ? { dhcp: null, accessPoint: undefined } : {}) })}><option value="lan">Local network</option><option value="wan">Upstream (WAN)</option></select></label>
                <label>Physical interface
                  <input required list="lignite-nics" placeholder="e.g. enp1s0f1" value={state().network.interface} onInput={e => patch({ interface: e.currentTarget.value })} />
                  <datalist id="lignite-nics"><For each={nics.data()?.interfaces || []}>{i => <option value={i.name}>{[i.wireless && 'Wi-Fi', i.driver, speed(i.speedMbps), i.up ? 'link up' : 'no link', i.mac].filter(Boolean).join(' · ')}</option>}</For></datalist>
                </label>
                <label>VLAN id<input inputmode="numeric" placeholder="untagged" value={state().vlan} onInput={e => setEditing({ ...state(), vlan: e.currentTarget.value })} /></label>
                <label>{state().network.kind === 'wan' ? 'Address (empty = DHCP client)' : 'Router address'}<input placeholder={state().network.kind === 'wan' ? 'DHCP client' : '192.168.10.1/24'} value={state().network.address || ''} onInput={e => patch({ address: e.currentTarget.value })} /></label>
                <Show when={state().network.kind === 'wan'} fallback={<label>MTU<input inputmode="numeric" placeholder="default" value={state().mtu} onInput={e => setEditing({ ...state(), mtu: e.currentTarget.value })} /></label>}>
                  <label>Gateway<input disabled={!state().network.address?.trim()} placeholder={state().network.address?.trim() ? '203.0.113.1' : 'from DHCP'} value={state().network.gateway || ''} onInput={e => patch({ gateway: e.currentTarget.value })} /></label>
                </Show>
              </div>
              <Show when={state().network.kind === 'wan'}>
                <div class="form-grid">
                  <label>MTU<input inputmode="numeric" placeholder="default" value={state().mtu} onInput={e => setEditing({ ...state(), mtu: e.currentTarget.value })} /></label>
                  <label>Metric<input inputmode="numeric" placeholder={`system’s own (${state().network.address?.trim() ? 0 : 1024})`} value={state().metric} onInput={e => setEditing({ ...state(), metric: e.currentTarget.value })} /></label>
                </div>
                <p class="muted-note">The metric is this network’s place among several upstream networks: the one with the lowest number carries the traffic while its link is up, and the next takes over when that link goes down.</p>
                <Show when={wireless(state().network.interface)}><p class="muted-note">{state().network.interface} is a Wi-Fi interface. Lignite gives it its address and its place among the upstream networks; joining the Wi-Fi network (its name and passphrase) stays with iwd or wpa_supplicant on the router.</p></Show>
              </Show>
              <Show when={nics.error()}><p class="muted-note">The router’s interface list is unavailable; type the interface name.</p></Show>
              <Show when={state().network.kind === 'lan' && (state().network.accessPoint || mayBeRadio(state().network.interface))}>
                <label class="inspector-check"><input type="checkbox" checked={!!state().network.accessPoint} onChange={e => (e.currentTarget.checked ? startAp() : patch({ accessPoint: undefined }))} />Offer this network as Wi-Fi (access point on {state().network.interface.trim() || 'this interface'})</label>
                <Show when={state().network.accessPoint}>
                  {ap => (
                    <>
                      <div class="form-grid">
                        <label>Wi-Fi name<input maxlength={32} placeholder="e.g. Home" value={ap().ssid} onInput={e => patchAp({ ssid: e.currentTarget.value })} /></label>
                        <label>Security<select value={ap().security} onChange={e => patchAp({ security: e.currentTarget.value as WifiSecurity })}><option value="wpa2">WPA2, with a passphrase</option><option value="open">Open, no passphrase</option></select></label>
                        <Show when={ap().security === 'wpa2'}>
                          <label>Passphrase<input type="password" autocomplete="new-password" maxlength={63} placeholder={hasPassphrase(ap().id) ? 'Stored on the router. Leave empty to keep it.' : '8 to 63 characters'} value={state().passphrase} onInput={e => setEditing({ ...state(), passphrase: e.currentTarget.value })} /></label>
                        </Show>
                        <label>Country<input maxlength={2} placeholder="e.g. US" autocapitalize="characters" spellcheck={false} value={ap().country} onInput={e => patchAp({ country: e.currentTarget.value.toUpperCase() })} /></label>
                        <label>Band<select value={ap().band} onChange={e => setEditing({ ...state(), network: { ...state().network, accessPoint: onBand(ap(), e.currentTarget.value as WifiBand) } })}><option value="5">5 GHz: faster, shorter reach</option><option value="2.4">2.4 GHz: slower, reaches further</option></select></label>
                        <label>Channel<select value={String(ap().channel)} onChange={e => setEditing({ ...state(), network: { ...state().network, accessPoint: onChannel(ap(), Number(e.currentTarget.value)) } })}><For each={channels(ap().band)}>{c => <option value={String(c)}>{channelLabel(ap().band, c)}</option>}</For></select></label>
                        <Show when={widths(ap().band, ap().channel).length > 1}>
                          <label>Channel width<select value={String(ap().width)} onChange={e => patchAp({ width: Number(e.currentTarget.value) })}><For each={widths(ap().band, ap().channel)}>{w => <option value={String(w)}>{w} MHz{w === 80 ? ' (fastest)' : w === 20 ? ' (most compatible)' : ''}</option>}</For></select></label>
                        </Show>
                      </div>
                      <label class="inspector-check"><input type="checkbox" checked={ap().isolate} onChange={e => patchAp({ isolate: e.currentTarget.checked })} />Keep the devices that join from reaching each other directly</label>
                      <label class="inspector-check"><input type="checkbox" checked={ap().hidden} onChange={e => patchAp({ hidden: e.currentTarget.checked })} />Do not announce the Wi-Fi name (devices have to be given it by hand)</label>
                      <Show when={ap().security === 'wpa2'} fallback={<div class="connection-warning">Without a passphrase anyone in range can join, and nothing sent over this Wi-Fi network is encrypted. It suits a guest network behind the guest portal, and little else.</div>}>
                        <p class="muted-note">The passphrase is sent to the router once, stored there where only root can read it, and never shown again. It is not part of the configuration or its exports.</p>
                      </Show>
                      <Show when={radioProblem(ap(), radioOf(state().network.interface))}>{problem => <div class="connection-warning">{problem()}</div>}</Show>
                      <p class="muted-note">The country decides which channels the radio may use. The devices that join get their addresses from the DHCP server below, and reach other networks only where a firewall rule allows it. Channels that need radar detection (52 to 144) are not offered.</p>
                    </>
                  )}
                </Show>
              </Show>
              <Show when={state().network.kind === 'lan'}>
                <label class="inspector-check"><input type="checkbox" checked={!!state().network.dhcp} onChange={e => patch({ dhcp: e.currentTarget.checked ? suggestPool(state().network.address) : null })} />Run a DHCP server on this network</label>
                <Show when={state().network.dhcp}>
                  <div class="form-grid three">
                    <label>First address<input required placeholder="192.168.10.100" value={state().network.dhcp!.start} onInput={e => patch({ dhcp: { ...state().network.dhcp!, start: e.currentTarget.value } })} /></label>
                    <label>Last address<input required placeholder="192.168.10.249" value={state().network.dhcp!.end} onInput={e => patch({ dhcp: { ...state().network.dhcp!, end: e.currentTarget.value } })} /></label>
                    <label>Lease (hours)<input required inputmode="numeric" value={state().lease} onInput={e => setEditing({ ...state(), lease: e.currentTarget.value })} /></label>
                  </div>
                </Show>
              </Show>
              <label class="inspector-check"><input type="checkbox" checked={state().network.management} onChange={e => patch({ management: e.currentTarget.checked })} />Allow this console and SSH from this network</label>
              <Show when={moving().length}><p classList={{ 'connection-warning': !state().network.management, 'muted-note': state().network.management }}>{handOverNote(moving(), state().network.management)}</p></Show>
              <Show when={state().network.management && state().network.kind === 'wan'}><div class="connection-warning">This exposes the management console and SSH to the upstream network. Prefer a VPN tunnel for remote administration.</div></Show>
              <label class="inspector-check"><input type="checkbox" checked={state().network.ping} onChange={e => patch({ ping: e.currentTarget.checked })} />Answer ping from this network</label>
              <label class="inspector-check"><input type="checkbox" checked={state().network.ipv6} onChange={e => patch({ ipv6: e.currentTarget.checked })} />{state().network.kind === 'wan' ? 'Ask the provider for IPv6 on this network, when IPv6 is on' : 'Give this network IPv6 addresses, when IPv6 is on'}</label>
              <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
              <div class="modal-actions">
                <Show when={state().original}><button type="button" class="button danger" onClick={remove}>Remove network</button></Show>
                <button type="button" class="button" onClick={() => setEditing(null)}>Cancel</button>
                <button type="submit" class="button primary" disabled={state().busy}>{state().busy ? 'Storing the passphrase…' : state().original ? 'Update draft' : 'Add to draft'}</button>
              </div>
            </form>
          </Modal>
        )}
      </Show>
    </>
  );
}
