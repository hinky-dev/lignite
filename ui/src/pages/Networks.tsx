import { createSignal, For, Show } from 'solid-js';
import { Plus, Power, Radar } from 'lucide-solid';
import { api, type Device, type Network } from '../api';
import { cfg, dropZone, layout, message, renameZone, status, toast, update, zoneReferences } from '../store';
import { cidrContains, parseCidr, speed } from '../format';
import { addressFrom, deviceStatus, normaliseMac } from '../devices';
import { positionInRegion, validCidr, validIPv4 } from '../topology';
import { Field, Modal, toNumber, usePoll } from '../ui';

type Editing = { original: string | null; network: Network; vlan: string; mtu: string; lease: string };

const blank = (): Network => ({ name: '', kind: 'lan', interface: '', vlan: null, address: '', gateway: null, mtu: null, dhcp: null, management: false, ping: true });

export default function Networks() {
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [error, setError] = createSignal('');
  const nics = usePoll(api.interfaces, 10000);
  const devices = usePoll(api.devices, 5000);
  /** When a wake signal was last sent to a machine (Unix seconds), by MAC. */
  const [wakeSent, setWakeSent] = createSignal<Record<string, number>>({});
  const [scanning, setScanning] = createSignal(false);
  const [scanOn, setScanOn] = createSignal('');
  const [manual, setManual] = createSignal<{ mac: string; network: string; busy: boolean; error: string } | null>(null);
  /** Draft networks carried by a hardware port, tagged ones marked with their VLAN id. */
  const usedBy = (port: string) => cfg().networks.filter(n => n.interface === port);
  const openOn = (port: string) => {
    open(null);
    patch({ interface: port });
  };
  const live = (zone: string) => status()?.interfaces.find(i => i.zone === zone);
  // Mirrors the router: Linux interface names stop at 15 characters, so a VLAN on a long parent name is vlan<id>.
  const ifname = (n: Network) => (!n.vlan ? n.interface : `${n.interface}.${n.vlan}`.length <= 15 ? `${n.interface}.${n.vlan}` : `vlan${n.vlan}`);
  const open = (n: Network | null) => {
    const network = structuredClone(n || blank());
    setEditing({ original: n?.name ?? null, network, vlan: network.vlan ? String(network.vlan) : '', mtu: network.mtu ? String(network.mtu) : '', lease: String(network.dhcp?.leaseHours ?? 12) });
    setError('');
  };
  const patch = (p: Partial<Network>) => setEditing({ ...editing()!, network: { ...editing()!.network, ...p } });

  function suggestPool(address: string | null) {
    const c = parseCidr(address);
    if (!c || c.prefix > 24) return { start: '', end: '', leaseHours: 12 };
    const base = address!.split('/')[0].split('.').slice(0, 3).join('.');
    return { start: `${base}.100`, end: `${base}.249`, leaseHours: 12 };
  }

  function save(e: SubmitEvent) {
    e.preventDefault();
    const state = editing()!;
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
    if (n.dhcp) {
      const lease = toNumber(state.lease);
      if (!validIPv4(n.dhcp.start) || !validIPv4(n.dhcp.end)) return setError('Enter the first and last address of the DHCP pool.');
      if (!cidrContains(n.address, n.dhcp.start) || !cidrContains(n.address, n.dhcp.end)) return setError('The DHCP pool must lie inside this network’s subnet.');
      if (lease === null || lease < 1 || lease > 8760) return setError('Lease time must be between 1 and 8760 hours.');
      n.dhcp = { start: n.dhcp.start.trim(), end: n.dhcp.end.trim(), leaseHours: lease };
    }
    update(c => {
      const index = c.networks.findIndex(x => x.name === state.original);
      if (index >= 0) { c.networks[index] = n; renameZone(c, state.original!, n.name); } else c.networks.push(n);
    });
    setEditing(null);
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
  const scanTarget = () => locals().find(n => n.name === scanOn())?.name || locals()[0]?.name || '';
  const label = (d: Device) => d.name || d.address || d.mac;
  const hostFor = (d: Device) => cfg().hosts.find(h => h.mac?.toLowerCase() === d.mac);
  function makeStatic(d: Device) {
    const zone = d.zone && cfg().networks.some(n => n.name === d.zone) ? d.zone : cfg().networks.find(n => cidrContains(n.address, d.address || ''))?.name;
    if (!zone || !d.address) return toast('This device is not on a configured network.');
    const address = d.address;
    update(c => {
      const sameAddress = c.hosts.find(h => h.address === address);
      if (sameAddress) { sameAddress.mac = d.mac; return; }
      c.hosts.push({ id: crypto.randomUUID(), name: d.name || address, address, zone, mac: d.mac, position: positionInRegion(zone, c.hosts.filter(h => h.zone === zone).length, layout()) });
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
    const network = scanTarget();
    if (!network || scanning()) return;
    setScanning(true);
    try {
      const r = await api.scanDevices(network);
      toast(r.asked ? `Scan of ${r.network} finished: ${r.online} ${r.online === 1 ? 'machine is' : 'machines are'} online.` : 'Demo mode: nothing was scanned.');
      await devices.refresh();
    } catch (e) {
      toast(`Scan failed: ${message(e)}`);
    } finally {
      setScanning(false);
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

  async function wakeManual(e: SubmitEvent) {
    e.preventDefault();
    const state = manual()!;
    const mac = normaliseMac(state.mac);
    if (!mac) return setManual({ ...state, error: 'Enter the machine’s hardware (MAC) address, such as 3c:22:fb:12:34:56.' });
    setManual({ ...state, busy: true, error: '' });
    if (await wake(mac, mac, state.network || undefined)) setManual(null);
    else setManual({ ...state, busy: false });
  }

  return (
    <>
      <section class="surface rule-surface flush-top">
        <div class="section-title"><div class="rule-title"><h2>Networks</h2><span class="count-badge">{cfg().networks.length}</span></div><button class="button primary" onClick={() => open(null)}><Plus size={14} />Add network</button></div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>NAME</th><th>KIND</th><th>INTERFACE</th><th>ROUTER ADDRESS</th><th>DHCP SERVER</th><th>ACCESS</th><th>LINK</th><th /></tr></thead>
            <tbody>
              <For each={cfg().networks}>
                {n => (
                  <tr>
                    <td><button class="rule-name" onClick={() => open(n)}>{n.name}</button></td>
                    <td><span class="zone-chip">{n.kind === 'wan' ? 'Upstream (WAN)' : 'Local'}</span></td>
                    <td><code>{ifname(n)}</code><Show when={n.vlan}><small class="host-address">VLAN {n.vlan} on {n.interface}</small></Show></td>
                    <td><code>{n.address || 'DHCP client'}</code><small class="host-address">{live(n.name)?.addresses[0] && live(n.name)!.addresses[0] !== n.address ? `now ${live(n.name)!.addresses[0]}` : n.gateway ? `gateway ${n.gateway}` : ''}</small></td>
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
          <div class="rule-title"><h2>Devices</h2><span class="count-badge">{devices.data()?.devices.length ?? 0}</span></div>
          <div class="title-actions">
            <Show when={locals().length > 1}>
              <select aria-label="Network to scan" value={scanTarget()} onChange={e => setScanOn(e.currentTarget.value)}><For each={locals()}>{n => <option value={n.name}>{n.name}</option>}</For></select>
            </Show>
            <button class="button" disabled={scanning() || !scanTarget()} onClick={scan}><Radar size={14} />{scanning() ? 'Scanning…' : locals().length > 1 ? 'Scan' : 'Scan network'}</button>
            <button class="button" onClick={() => setManual({ mac: '', network: '', busy: false, error: '' })}><Power size={14} />Wake by address</button>
          </div>
        </div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>DEVICE</th><th>ADDRESS · MAC</th><th>NETWORK</th><th>STATUS</th><th>ADDRESS FROM</th><th /></tr></thead>
            <tbody>
              <For each={devices.data()?.devices || []}>
                {d => {
                  const state = () => deviceStatus(d, Date.now() / 1000, devices.data()?.settled ?? false, wakeSent()[d.mac]);
                  return (
                    <tr>
                      <td><span class="rule-name">{d.name || 'Unnamed device'}</span></td>
                      <td><code>{d.address || '—'}</code><small class="host-address">{d.mac}</small></td>
                      <td>{d.zone ? <span class="zone-chip">{d.zone}</span> : <span class="muted-note">—</span>}</td>
                      <td><span class="up-badge" classList={{ down: state().tone === 'down', pending: state().tone === 'pending' }}>{state().text}</span></td>
                      <td>{addressFrom(d)}<Show when={d.addressing === 'dhcp' && d.leaseExpires}><small class="host-address">until {shortTime(d.leaseExpires!)}</small></Show></td>
                      <td class="row-actions">
                        <Show when={!d.online}><button class="text-button" onClick={() => wake(d.mac, label(d), d.zone || undefined)}>Wake</button></Show>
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
          <Show when={!devices.error() && !devices.data()?.devices.length}><div class="empty">{devices.data() ? 'The router has not seen any machines on its local networks yet. Scan a network to look for them.' : 'Loading…'}</div></Show>
        </div>
        <div class="table-footer"><span>Every machine the router has seen on its local networks, however it got its address. Machines that are off stay listed so they can be woken. Scan looks for machines that are on but have not talked to the router. Wake only works for a machine with Wake-on-LAN switched on in its own settings, connected by cable to the same network.</span></div>
      </section>

      <Show when={manual()}>
        {state => (
          <Modal title="Wake by address" onClose={() => !state().busy && setManual(null)} intro="For a machine that is not in the list yet. The router broadcasts a Wake-on-LAN signal carrying the machine’s hardware address; nothing confirms that it arrived.">
            <form onSubmit={wakeManual}>
              <div class="form-grid">
                <label>Hardware (MAC) address<input required autofocus placeholder="3c:22:fb:12:34:56" value={state().mac} onInput={e => setManual({ ...state(), mac: e.currentTarget.value, error: '' })} /></label>
                <label>Network<select value={state().network} onChange={e => setManual({ ...state(), network: e.currentTarget.value })}><option value="">{locals().length > 1 ? 'Every local network' : locals()[0]?.name || 'Local network'}</option><Show when={locals().length > 1}><For each={locals()}>{n => <option value={n.name}>{n.name}</option>}</For></Show></select></label>
              </div>
              <Show when={state().error}><p class="connection-error" role="alert">{state().error}</p></Show>
              <div class="modal-actions"><button type="button" class="button" disabled={state().busy} onClick={() => setManual(null)}>Cancel</button><button type="submit" class="button primary" disabled={state().busy}>{state().busy ? 'Sending…' : 'Send wake signal'}</button></div>
            </form>
          </Modal>
        )}
      </Show>

      <Show when={editing()}>
        {state => (
          <Modal title={state().original ? `Edit ${state().original}` : 'Add network'} wide onClose={() => setEditing(null)} intro="Changes stay in your draft until you review and apply them.">
            <form onSubmit={save}>
              <div class="form-grid">
                <label>Name<input required maxlength={24} placeholder="e.g. Guest" value={state().network.name} onInput={e => patch({ name: e.currentTarget.value })} /></label>
                <label>Kind<select value={state().network.kind} onChange={e => patch({ kind: e.currentTarget.value as Network['kind'], ...(e.currentTarget.value === 'wan' ? { dhcp: null } : {}) })}><option value="lan">Local network</option><option value="wan">Upstream (WAN)</option></select></label>
                <label>Physical interface
                  <input required list="lignite-nics" placeholder="e.g. enp1s0f1" value={state().network.interface} onInput={e => patch({ interface: e.currentTarget.value })} />
                  <datalist id="lignite-nics"><For each={nics.data()?.interfaces || []}>{i => <option value={i.name}>{[i.driver, speed(i.speedMbps), i.up ? 'link up' : 'no link', i.mac].filter(Boolean).join(' · ')}</option>}</For></datalist>
                </label>
                <label>VLAN id<input inputmode="numeric" placeholder="untagged" value={state().vlan} onInput={e => setEditing({ ...state(), vlan: e.currentTarget.value })} /></label>
                <label>{state().network.kind === 'wan' ? 'Address (empty = DHCP client)' : 'Router address'}<input placeholder={state().network.kind === 'wan' ? 'DHCP client' : '192.168.10.1/24'} value={state().network.address || ''} onInput={e => patch({ address: e.currentTarget.value })} /></label>
                <Show when={state().network.kind === 'wan'} fallback={<label>MTU<input inputmode="numeric" placeholder="default" value={state().mtu} onInput={e => setEditing({ ...state(), mtu: e.currentTarget.value })} /></label>}>
                  <label>Gateway<input disabled={!state().network.address?.trim()} placeholder={state().network.address?.trim() ? '203.0.113.1' : 'from DHCP'} value={state().network.gateway || ''} onInput={e => patch({ gateway: e.currentTarget.value })} /></label>
                </Show>
              </div>
              <Show when={state().network.kind === 'wan'}><Field label="MTU"><input inputmode="numeric" placeholder="default" value={state().mtu} onInput={e => setEditing({ ...state(), mtu: e.currentTarget.value })} /></Field></Show>
              <Show when={nics.error()}><p class="muted-note">The router’s interface list is unavailable; type the interface name.</p></Show>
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
              <Show when={state().network.management && state().network.kind === 'wan'}><div class="connection-warning">This exposes the management console and SSH to the upstream network. Prefer a VPN tunnel for remote administration.</div></Show>
              <label class="inspector-check"><input type="checkbox" checked={state().network.ping} onChange={e => patch({ ping: e.currentTarget.checked })} />Answer ping from this network</label>
              <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
              <div class="modal-actions">
                <Show when={state().original}><button type="button" class="button danger" onClick={remove}>Remove network</button></Show>
                <button type="button" class="button" onClick={() => setEditing(null)}>Cancel</button>
                <button type="submit" class="button primary">{state().original ? 'Update draft' : 'Add to draft'}</button>
              </div>
            </form>
          </Modal>
        )}
      </Show>
    </>
  );
}
