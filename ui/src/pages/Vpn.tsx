import { createSignal, For, Index, Show } from 'solid-js';
import { Check, Copy, Plus, UserPlus } from 'lucide-solid';
import { api, type WgPeer, type WgTunnel } from '../api';
import { cfg, dropZone, message, renameZone, update, zoneReferences } from '../store';
import { bytes, nextFreeAddress } from '../format';
import { validCidr } from '../topology';
import { Modal, toNumber, usePoll } from '../ui';

type TunnelEdit = { index: number | null; tunnel: WgTunnel; port: string };
type PeerEdit = { tunnel: number; index: number | null; peer: WgPeer; allowed: string; keepalive: string };

const validKey = (key: string) => /^[A-Za-z0-9+/]{43}=$/.test(key);

function ago(unix: number | null) {
  if (!unix) return 'never';
  const s = Math.max(0, Math.floor(Date.now() / 1000 - unix));
  if (s < 90) return `${s}s ago`;
  if (s < 5400) return `${Math.round(s / 60)}m ago`;
  if (s < 172800) return `${Math.round(s / 3600)}h ago`;
  return `${Math.round(s / 86400)}d ago`;
}

export default function Vpn() {
  const live = usePoll(api.vpnStatus, 5000);
  const [tunnelEdit, setTunnelEdit] = createSignal<TunnelEdit | null>(null);
  const [peerEdit, setPeerEdit] = createSignal<PeerEdit | null>(null);
  const [client, setClient] = createSignal<{ tunnel: number; name: string } | null>(null);
  const [issued, setIssued] = createSignal<{ name: string; text: string } | null>(null);
  const [error, setError] = createSignal(''), [busy, setBusy] = createSignal(false), [copied, setCopied] = createSignal(false);
  const tunnels = () => cfg().vpn.wireguard;
  const liveTunnel = (t: WgTunnel) => live.data()?.tunnels.find(x => x.interface === t.interface || x.name === t.name);
  const livePeer = (t: WgTunnel, key: string) => liveTunnel(t)?.peers.find(p => p.publicKey === key);

  function openTunnel(index: number | null) {
    const used = tunnels().map(t => t.interface);
    let n = 0;
    while (used.includes(`wg${n}`)) n++;
    const tunnel: WgTunnel = index === null
      ? { name: tunnels().some(t => t.name === 'VPN') ? `VPN${n}` : 'VPN', interface: `wg${n}`, address: `10.${90 + n}.0.1/24`, listenPort: 51820 + n, management: false, peers: [] }
      : structuredClone(tunnels()[index]);
    setTunnelEdit({ index, tunnel, port: String(tunnel.listenPort) });
    setError('');
  }
  const patchTunnel = (p: Partial<WgTunnel>) => setTunnelEdit({ ...tunnelEdit()!, tunnel: { ...tunnelEdit()!.tunnel, ...p } });
  function saveTunnel(e: SubmitEvent) {
    e.preventDefault();
    const state = tunnelEdit()!;
    const t: WgTunnel = { ...state.tunnel, name: state.tunnel.name.trim(), interface: state.tunnel.interface.trim(), address: state.tunnel.address.trim() };
    const others = tunnels().filter((_, i) => i !== state.index);
    const port = toNumber(state.port);
    if (!/^[A-Za-z][A-Za-z0-9_-]{0,23}$/.test(t.name) || t.name.toLowerCase() === 'any') return setError('Name the tunnel with a letter followed by letters, digits, - or _. “Any” is reserved.');
    if (others.some(x => x.name === t.name) || cfg().networks.some(n => n.name === t.name)) return setError('Another tunnel or network already uses this name.');
    if (!/^[A-Za-z0-9._-]{1,15}$/.test(t.interface) || others.some(x => x.interface === t.interface)) return setError('Choose a unique interface name such as wg0.');
    if (!validCidr(t.address)) return setError('Enter the router’s tunnel address with its prefix, such as 10.90.0.1/24.');
    if (port === null || port < 1 || port > 65535 || others.some(x => x.listenPort === port)) return setError('Choose a listen port from 1–65535 that no other tunnel uses.');
    t.listenPort = port;
    update(c => {
      if (state.index === null) c.vpn.wireguard.push(t);
      else { renameZone(c, c.vpn.wireguard[state.index].name, t.name); c.vpn.wireguard[state.index] = t; }
    });
    setTunnelEdit(null);
  }
  function removeTunnel() {
    const state = tunnelEdit()!;
    const name = tunnels()[state.index!].name;
    const reasons = zoneReferences(cfg(), name);
    if (reasons.length) return setError(`${name} is still used by ${reasons.join(' and ')}. Remove those first.`);
    update(c => { c.vpn.wireguard.splice(state.index!, 1); dropZone(c, name); });
    setTunnelEdit(null);
  }

  function openPeer(tunnel: number, index: number | null) {
    const peer: WgPeer = index === null ? { name: '', publicKey: '', allowedIps: [] } : structuredClone(tunnels()[tunnel].peers[index]);
    setPeerEdit({ tunnel, index, peer, allowed: peer.allowedIps.join(', '), keepalive: peer.keepalive ? String(peer.keepalive) : '' });
    setError('');
  }
  const patchPeer = (p: Partial<WgPeer>) => setPeerEdit({ ...peerEdit()!, peer: { ...peerEdit()!.peer, ...p } });
  function savePeer(e: SubmitEvent) {
    e.preventDefault();
    const state = peerEdit()!;
    const allowedIps = state.allowed.split(/[\s,]+/).filter(Boolean);
    const peer: WgPeer = { name: state.peer.name.trim(), publicKey: state.peer.publicKey.trim(), allowedIps };
    if (!peer.name) return setError('Give the peer a name.');
    if (!validKey(peer.publicKey)) return setError('The public key must be the 44-character WireGuard key ending in “=”.');
    if (tunnels().some((t, ti) => t.peers.some((p, pi) => p.publicKey === peer.publicKey && !(ti === state.tunnel && pi === state.index)))) return setError('Another peer already uses this public key.');
    if (!allowedIps.length || !allowedIps.every(validCidr)) return setError('List the addresses routed to this peer as CIDRs, such as 10.90.0.2/32.');
    const endpoint = state.peer.endpoint?.trim();
    if (endpoint) {
      if (!/^[A-Za-z0-9.-]+:\d{1,5}$/.test(endpoint)) return setError('The endpoint must look like host:port.');
      peer.endpoint = endpoint;
    }
    if (state.keepalive.trim()) {
      const keepalive = toNumber(state.keepalive);
      if (keepalive === null || keepalive < 1 || keepalive > 65535) return setError('Keepalive must be a number of seconds, or empty.');
      peer.keepalive = keepalive;
    }
    update(c => { const peers = c.vpn.wireguard[state.tunnel].peers; if (state.index === null) peers.push(peer); else peers[state.index] = peer; });
    setPeerEdit(null);
  }

  async function addClient(e: SubmitEvent) {
    e.preventDefault();
    const state = client()!;
    const t = tunnels()[state.tunnel];
    const name = state.name.trim();
    if (!name) return setError('Give the client a name, such as “Laptop”.');
    const address = nextFreeAddress(t.address, t.peers.flatMap(p => p.allowedIps));
    if (!address) return setError('No free address is left in this tunnel’s subnet.');
    setBusy(true); setError('');
    try {
      const keys = await api.keypair();
      const routerKey = liveTunnel(t)?.publicKey;
      update(c => { c.vpn.wireguard[state.tunnel].peers.push({ name, publicKey: keys.publicKey, allowedIps: [`${address}/32`] }); });
      const text = [
        '[Interface]',
        `PrivateKey = ${keys.privateKey}`,
        `Address = ${address}/32`,
        `DNS = ${t.address.split('/')[0]}`,
        '',
        '[Peer]',
        routerKey ? `PublicKey = ${routerKey}` : '# The router creates this tunnel’s key when you apply. Then copy its public key\n# from the VPN page and replace the next line.\nPublicKey = <router-public-key>',
        `Endpoint = <your-public-address>:${t.listenPort}`,
        'AllowedIPs = 0.0.0.0/0',
        'PersistentKeepalive = 25',
        '',
      ].join('\n');
      setIssued({ name, text });
      setClient(null); setCopied(false);
    } catch (err) { setError(message(err)); } finally { setBusy(false); }
  }
  async function copy(text: string) {
    try { await navigator.clipboard.writeText(text); setCopied(true); } catch { setCopied(false); }
  }

  return (
    <>
      <Show when={!tunnels().length}>
        <section class="surface empty-state">
          <h2>No VPN tunnels yet</h2>
          <p>A WireGuard tunnel lets your own devices reach home from anywhere, or links this router to another site. Each tunnel is its own firewall zone, so nothing is reachable through it until a rule allows it.</p>
          <button class="button primary" onClick={() => openTunnel(null)}><Plus size={14} />Add WireGuard tunnel</button>
        </section>
      </Show>
      <Index each={tunnels()}>
        {(t, ti) => (
          <section class="surface rule-surface" classList={{ 'flush-top': ti === 0 }}>
            <div class="section-title">
              <div class="rule-title"><h2>{t().name}</h2><span class="tiny-tag">WIREGUARD</span><span class="count-badge">{t().peers.length} peer{t().peers.length === 1 ? '' : 's'}</span></div>
              <div class="rule-tools"><button class="button" onClick={() => openTunnel(ti)}>Edit tunnel</button><button class="button" onClick={() => openPeer(ti, null)}><Plus size={13} />Add peer</button><button class="button primary" onClick={() => { setClient({ tunnel: ti, name: '' }); setError(''); }}><UserPlus size={14} />Add client</button></div>
            </div>
            <div class="facts">
              <div><span>Interface</span><code>{t().interface}</code></div>
              <div><span>Router address</span><code>{t().address}</code></div>
              <div><span>Listen port</span><code>UDP {t().listenPort}</code></div>
              <div><span>Console &amp; SSH</span><b>{t().management ? 'Allowed' : 'Not allowed'}</b></div>
              <div class="wide"><span>Router public key</span><code>{liveTunnel(t())?.publicKey || 'Created when this tunnel is first applied'}</code></div>
            </div>
            <div class="table-scroll">
              <table>
                <thead><tr><th>PEER</th><th>ROUTED ADDRESSES</th><th>PUBLIC KEY</th><th>LAST HANDSHAKE</th><th>TRANSFER</th><th /></tr></thead>
                <tbody>
                  <Index each={t().peers}>
                    {(p, pi) => (
                      <tr>
                        <td><button class="rule-name" onClick={() => openPeer(ti, pi)}>{p().name}</button><Show when={p().endpoint}><small class="host-address">dials {p().endpoint}</small></Show></td>
                        <td><code>{p().allowedIps.join(', ')}</code></td>
                        <td><code title={p().publicKey}>{p().publicKey.slice(0, 12)}…</code></td>
                        <td>{livePeer(t(), p().publicKey) ? <>{ago(livePeer(t(), p().publicKey)!.latestHandshake)}<small class="host-address">{livePeer(t(), p().publicKey)!.endpoint || ''}</small></> : <span class="muted-note">—</span>}</td>
                        <td>{livePeer(t(), p().publicKey) ? <code>↓ {bytes(livePeer(t(), p().publicKey)!.rxBytes)} ↑ {bytes(livePeer(t(), p().publicKey)!.txBytes)}</code> : <span class="muted-note">—</span>}</td>
                        <td><button class="text-button" onClick={() => openPeer(ti, pi)}>Edit</button></td>
                      </tr>
                    )}
                  </Index>
                </tbody>
              </table>
              <Show when={!t().peers.length}><div class="empty">No peers yet. Add client creates keys and a ready-to-import configuration.</div></Show>
            </div>
          </section>
        )}
      </Index>
      <Show when={tunnels().length}><div class="page-actions"><button class="button" onClick={() => openTunnel(null)}><Plus size={14} />Add another tunnel</button><Show when={live.error()}><span class="muted-note">Live status unavailable: {live.error()}</span></Show></div></Show>

      <Show when={tunnelEdit()}>
        {state => (
          <Modal title={state().index === null ? 'Add WireGuard tunnel' : `Edit ${tunnels()[state().index!]?.name}`} onClose={() => setTunnelEdit(null)} intro="The tunnel becomes a firewall zone. Add rules on the Firewall page to decide what its peers can reach.">
            <form onSubmit={saveTunnel}>
              <div class="form-grid">
                <label>Zone name<input required maxlength={24} value={state().tunnel.name} onInput={e => patchTunnel({ name: e.currentTarget.value })} /></label>
                <label>Interface<input required maxlength={15} value={state().tunnel.interface} onInput={e => patchTunnel({ interface: e.currentTarget.value })} /></label>
                <label>Router tunnel address<input required placeholder="10.90.0.1/24" value={state().tunnel.address} onInput={e => patchTunnel({ address: e.currentTarget.value })} /></label>
                <label>Listen port (UDP)<input required inputmode="numeric" value={state().port} onInput={e => setTunnelEdit({ ...state(), port: e.currentTarget.value })} /></label>
              </div>
              <label class="inspector-check"><input type="checkbox" checked={state().tunnel.management} onChange={e => patchTunnel({ management: e.currentTarget.checked })} />Allow this console and SSH through the tunnel</label>
              <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
              <div class="modal-actions">
                <Show when={state().index !== null}><button type="button" class="button danger" onClick={removeTunnel}>Remove tunnel</button></Show>
                <button type="button" class="button" onClick={() => setTunnelEdit(null)}>Cancel</button>
                <button type="submit" class="button primary">{state().index === null ? 'Add to draft' : 'Update draft'}</button>
              </div>
            </form>
          </Modal>
        )}
      </Show>

      <Show when={peerEdit()}>
        {state => (
          <Modal title={state().index === null ? 'Add peer' : 'Edit peer'} onClose={() => setPeerEdit(null)} intro="Use this for a device that already has its own key pair, or for a site-to-site link. For a phone or laptop, Add client is quicker.">
            <form onSubmit={savePeer}>
              <label>Name<input required maxlength={48} value={state().peer.name} onInput={e => patchPeer({ name: e.currentTarget.value })} /></label>
              <label>Public key<input required spellcheck={false} placeholder="44 characters, ends with =" value={state().peer.publicKey} onInput={e => patchPeer({ publicKey: e.currentTarget.value })} /></label>
              <label>Routed addresses<input required placeholder="10.90.0.2/32, 192.168.50.0/24" value={state().allowed} onInput={e => setPeerEdit({ ...state(), allowed: e.currentTarget.value })} /></label>
              <div class="form-grid">
                <label>Endpoint (optional)<input placeholder="host:port" value={state().peer.endpoint || ''} onInput={e => patchPeer({ endpoint: e.currentTarget.value })} /></label>
                <label>Keepalive seconds (optional)<input inputmode="numeric" placeholder="25" value={state().keepalive} onInput={e => setPeerEdit({ ...state(), keepalive: e.currentTarget.value })} /></label>
              </div>
              <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
              <div class="modal-actions">
                <Show when={state().index !== null}><button type="button" class="button danger" onClick={() => { update(c => { c.vpn.wireguard[state().tunnel].peers.splice(state().index!, 1); }); setPeerEdit(null); }}>Remove peer</button></Show>
                <button type="button" class="button" onClick={() => setPeerEdit(null)}>Cancel</button>
                <button type="submit" class="button primary">{state().index === null ? 'Add to draft' : 'Update draft'}</button>
              </div>
            </form>
          </Modal>
        )}
      </Show>

      <Show when={client()}>
        {state => (
          <Modal title="Add client" onClose={() => !busy() && setClient(null)} intro="The router generates a key pair, gives the client the next free address in the tunnel, and shows its configuration once. The private key is not stored anywhere.">
            <form onSubmit={addClient}>
              <label>Client name<input required autofocus maxlength={48} placeholder="e.g. Laptop" value={state().name} onInput={e => setClient({ ...state(), name: e.currentTarget.value })} /></label>
              <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
              <div class="modal-actions"><button type="button" class="button" disabled={busy()} onClick={() => setClient(null)}>Cancel</button><button type="submit" class="button primary" disabled={busy()}>{busy() ? 'Generating…' : 'Generate configuration'}</button></div>
            </form>
          </Modal>
        )}
      </Show>

      <Show when={issued()}>
        {state => (
          <Modal title={`Configuration for ${state().name}`} wide onClose={() => setIssued(null)} intro="Copy this now and import it into the WireGuard app on the device. It contains the client’s private key and will not be shown again. The peer is in your draft; apply to let it connect.">
            <pre class="code-block" tabindex="0">{state().text}</pre>
            <p class="section-note">Replace <code>&lt;your-public-address&gt;</code> with this router’s public IP address or DNS name. AllowedIPs 0.0.0.0/0 sends all of the client’s traffic through the tunnel; narrow it to your local subnets to route only those.</p>
            <div class="modal-actions"><button class="button" onClick={() => copy(state().text)}>{copied() ? <Check size={14} /> : <Copy size={14} />}{copied() ? 'Copied' : 'Copy configuration'}</button><button class="button primary" onClick={() => setIssued(null)}>Done</button></div>
          </Modal>
        )}
      </Show>
    </>
  );
}
