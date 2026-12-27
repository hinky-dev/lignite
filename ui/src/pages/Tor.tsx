import { createSignal, For, Show } from 'solid-js';
import { EyeOff, Globe, RefreshCw, Router, ShieldAlert, ShieldOff } from 'lucide-solid';
import { api, type TorSettings, type TorStatus } from '../api';
import { applied, cfg, message, toast, update, zones } from '../store';
import { Setting, Toggle, useLive, ZoneChecks } from '../ui';

type Mode = 'off' | 'networks' | 'router' | 'paranoid';

/** The four arrangements offered as cards. "Paranoid" is whole router plus the router's own traffic. */
export const torMode = (tor: TorSettings): Mode =>
  tor.scope === 'networks' ? 'networks' : tor.scope === 'all' ? (tor.routerTraffic === 'tor' ? 'paranoid' : 'router') : 'off';

const modes: Array<{ id: Mode; title: string; text: string; icon: () => any }> = [
  { id: 'off', title: 'Off', text: 'No network is routed through Tor.', icon: () => <ShieldOff size={18} /> },
  { id: 'networks', title: 'Selected networks', text: 'Only the networks you choose go through Tor. The rest stay direct.', icon: () => <Globe size={18} /> },
  { id: 'router', title: 'Whole router', text: 'Every local network and VPN tunnel goes through Tor. The router’s own traffic stays direct.', icon: () => <Router size={18} /> },
  { id: 'paranoid', title: 'Paranoid', text: 'Every network and the router’s own traffic. Nothing reaches the internet except through Tor.', icon: () => <ShieldAlert size={18} /> },
];

const modeNames: Record<string, string> = { off: 'Off', networks: 'Selected networks', router: 'Whole router', paranoid: 'Paranoid', 'router-traffic': 'Router’s own traffic only' };

export default function Tor() {
  // Tor is a plugin: its settings are its entry in the draft, and what it
  // observes arrives with every other switched-on plugin's.
  const all = useLive('pluginStatus');
  // Until the router is running the plugin there is nothing for Tor to report: it is simply not in use.
  const idle: TorStatus = { running: false, bootstrap: 0, summary: '', circuitEstablished: false, version: null, mode: 'off', paranoid: false, networks: [] };
  const live = {
    data: (): TorStatus | null => { const s = all.data()?.tor; return s && !s.error ? (s as TorStatus) : all.data() && !applied()?.plugins.tor?.enabled ? idle : null; },
    error: () => all.error() || all.data()?.tor?.error || '',
  };
  const [busy, setBusy] = createSignal(false);
  const defaults: TorSettings = { scope: 'off', networks: [], routerTraffic: 'direct', directNtp: true };
  const tor = (): TorSettings => ({ ...defaults, ...(cfg().plugins.tor?.settings || {}) });
  /** Changes Tor's settings in the draft. */
  const change = (edit: (t: TorSettings) => void) => update(c => {
    const t: TorSettings = { ...defaults, ...(c.plugins.tor?.settings || {}) };
    edit(t);
    c.plugins.tor = { enabled: c.plugins.tor?.enabled ?? true, settings: t };
  });
  const mode = () => torMode(tor());
  const routed = () => (tor().scope === 'all' ? zones().filter(z => z.kind !== 'wan').map(z => z.name) : tor().scope === 'networks' ? tor().networks : []);
  const pendingChange = () => JSON.stringify(applied()?.plugins.tor) !== JSON.stringify(cfg().plugins.tor);

  function choose(m: Mode) {
    change(t => {
      if (m === 'off') { t.scope = 'off'; t.routerTraffic = 'direct'; }
      if (m === 'networks') t.scope = 'networks';
      if (m === 'router') { t.scope = 'all'; t.routerTraffic = 'direct'; }
      if (m === 'paranoid') { t.scope = 'all'; t.routerTraffic = 'tor'; }
    });
  }

  async function newIdentity() {
    setBusy(true);
    try { await api.pluginAction('tor', 'new-identity'); toast('Tor will use fresh circuits for new connections.'); } catch (e) { toast(`Could not ask Tor: ${message(e)}`); } finally { setBusy(false); }
  }

  return (
    <>
      <section class="surface">
        <div class="section-title"><h2>What goes through Tor</h2><span class="tiny-tag">{modeNames[mode()].toUpperCase()}</span></div>
        <div class="mode-grid" role="radiogroup" aria-label="Tor scope">
          <For each={modes}>
            {m => (
              <button type="button" role="radio" aria-checked={mode() === m.id} class="mode-card" classList={{ chosen: mode() === m.id, alert: m.id === 'paranoid' }} onClick={() => choose(m.id)}>
                <span class="mode-icon">{m.icon()}</span>
                <strong>{m.title}</strong>
                <small>{m.text}</small>
              </button>
            )}
          </For>
        </div>
        <Show when={tor().scope === 'networks'}>
          <span class="eyebrow">NETWORKS ROUTED THROUGH TOR</span>
          <ZoneChecks zones={zones().filter(z => z.kind !== 'wan')} value={tor().networks} onChange={v => change(t => { t.networks = v; })} />
          <Show when={!tor().networks.length}><div class="connection-warning">Choose at least one network, or pick another option above.</div></Show>
        </Show>
        <Show when={pendingChange()}><p class="section-note">These settings are part of your draft. Review &amp; apply to put them into effect; the router installs Tor from Debian the first time.</p></Show>
      </section>

      <div class="page-grid">
        <section class="surface">
          <div class="section-title"><h2>The router’s own traffic</h2><span class="tiny-tag">{tor().routerTraffic === 'tor' ? 'THROUGH TOR' : 'DIRECT'}</span></div>
          <label class="field">Updates, blocklist and detection-rule downloads
            <select value={tor().routerTraffic} onChange={e => change(t => { t.routerTraffic = e.currentTarget.value as 'direct' | 'tor'; })}>
              <option value="direct">Direct — over your normal connection</option>
              <option value="tor">Through Tor</option>
            </select>
            <small>{tor().routerTraffic === 'tor'
              ? 'The router itself reaches the internet only through Tor. Its downloads will be slow, and fail while Tor is not connected.'
              : 'The router’s own downloads use your normal connection and are visible to your provider as coming from this router.'}</small>
          </label>
          <Show when={tor().routerTraffic === 'tor'}>
            <Setting title="Keep time synchronisation direct" note="Time sync cannot travel through Tor, and Tor stops working when the clock drifts. Turn this off only if the clock is kept right some other way.">
              <Toggle label="Keep time synchronisation direct" checked={tor().directNtp} onChange={v => change(t => { t.directNtp = v; })} />
            </Setting>
          </Show>
          <Show when={tor().scope === 'all' && tor().routerTraffic === 'tor'}><div class="connection-warning"><EyeOff size={13} /> Paranoid mode: with every network and the router itself behind Tor, nothing leaves for the internet any other way.</div></Show>
        </section>

        <section class="surface">
          <div class="section-title"><h2>Tor on the router</h2><span class="tiny-tag">OBSERVED</span></div>
          <div class="health-line"><span>Applied mode</span><b>{live.data() ? modeNames[live.data()!.mode] || live.data()!.mode : '—'}</b></div>
          <div class="health-line"><span>Service</span><b classList={{ amber: !!live.data() && live.data()!.mode !== 'off' && !live.data()!.running }}>{live.data() ? (live.data()!.running ? 'Running' : live.data()!.mode === 'off' ? 'Not in use' : 'Not running') : '—'}</b></div>
          <div class="health-line"><span>Connection to the Tor network</span><b classList={{ amber: !!live.data()?.running && live.data()!.bootstrap < 100 }}>{live.data()?.running ? `${live.data()!.bootstrap}% · ${live.data()!.summary || '…'}` : '—'}</b></div>
          <div class="health-line"><span>Networks behind Tor</span><b>{live.data()?.networks.length ? live.data()!.networks.join(', ') : 'None'}</b></div>
          <div class="health-line"><span>Tor version</span><b>{live.data()?.version || '—'}</b></div>
          <Show when={live.error()}><p class="connection-error" role="alert">{live.error()}</p></Show>
          <div class="button-row"><button class="button" disabled={busy() || !live.data()?.running} onClick={newIdentity}><RefreshCw size={14} />{busy() ? 'Asking…' : 'New identity'}</button></div>
          <p class="section-note">New identity makes Tor use fresh circuits for new connections, which usually changes the address sites see.</p>
        </section>
      </div>

      <section class="surface">
        <div class="section-title"><h2>What to expect{routed().length ? ` on ${routed().join(', ')}` : ''}</h2><span class="tiny-tag">LIMITS</span></div>
        <ul class="plain-list">
          <li><b>Web browsing and other TCP traffic</b> goes through Tor, along with name lookups. It is noticeably slower.</li>
          <li><b>Calls, most games and anything else using UDP</b> does not work. Tor cannot carry it, and the router refuses it rather than let it out directly.</li>
          <li><b>If Tor is down, there is no internet</b> on these networks. Traffic never falls back to your normal connection.</li>
          <li><b>Your other local networks stay reachable</b>, subject to the firewall rules, and are never sent through Tor.</li>
          <li><b>Sites see a Tor address, not yours</b>, but the devices and browsers still identify themselves through logins and cookies. For anonymity, use Tor Browser.</li>
          <li><b>Addresses ending in .onion work</b> from these networks.</li>
          <li><b>Ad and tracker blocking</b> keeps working in Whole router and Paranoid modes. With Selected networks, those networks’ name lookups go straight to Tor and are not filtered.</li>
        </ul>
      </section>
    </>
  );
}
