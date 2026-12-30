import { For, Show } from 'solid-js';
import { api } from '../api';
import { cfg, update, zones } from '../store';
import { clock } from '../format';
import { Setting, StringList, Toggle, useLive, ZoneChecks } from '../ui';
import { RuleLink } from '../QuickRule';
import { serviceOf } from '../quickrule';

const expression = (value: string) => (/^[A-Za-z0-9:._*\-\/ ]{1,120}$/.test(value) ? '' : 'Use a suricata-update match such as group:emerging-malware.rules or a rule id.');

export default function Ids() {
  const alerts = useLive('alerts');
  const ids = () => cfg().ids;
  const severity = (n: number) => (n <= 1 ? 'High' : n === 2 ? 'Medium' : 'Low');
  return (
    <>
      <div class="page-grid">
        <section class="surface">
          <div class="section-title"><h2>Suricata</h2><Toggle label="Intrusion detection" checked={ids().enabled} onChange={v => update(c => { c.ids.enabled = v; })} /></div>
          <p class="section-note">Suricata inspects traffic against the Emerging Threats rule set, which the router downloads from its original source and refreshes daily.</p>
          <label class="field">Mode
            <select value={ids().mode} onChange={e => update(c => { c.ids.mode = e.currentTarget.value as 'ids' | 'ips'; })}>
              <option value="ids">Detect (IDS) — watch a copy of the traffic and raise alerts</option>
              <option value="ips">Prevent (IPS) — inspect forwarded traffic inline and drop matches</option>
            </select>
          </label>
          <Show when={ids().mode === 'ips'}>
            <div class="connection-warning">Inline prevention passes every forwarded packet through Suricata, which costs throughput, and it turns off flow offload. Rules only drop traffic if they match one of the drop expressions; everything else still raises alerts.</div>
          </Show>
          <Show when={ids().enabled && ids().mode === 'ids' && !ids().networks.length}><div class="connection-warning">Choose at least one network to monitor.</div></Show>
        </section>
        <section class="surface">
          <div class="section-title"><h2>Monitored networks</h2><span class="tiny-tag">DETECT MODE</span></div>
          <p class="section-note">In detect mode Suricata listens on the interfaces of these networks. Prevent mode always covers all forwarded traffic.</p>
          <ZoneChecks zones={zones().filter(z => z.kind !== 'vpn')} value={ids().networks} onChange={v => update(c => { c.ids.networks = v; })} />
        </section>
        <section class="surface span-2">
          <div class="section-title"><h2>Drop expressions</h2><span class="tiny-tag">PREVENT MODE</span></div>
          <p class="section-note">Rules matching these suricata-update expressions are switched from alert to drop when prevent mode is on.</p>
          <StringList label="Drop expression" placeholder="group:emerging-malware.rules" value={ids().drop} check={expression} onChange={v => update(c => { c.ids.drop = v; })} />
        </section>
      </div>
      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Alerts</h2><span class="count-badge">{alerts.data()?.alerts.length ?? 0}</span></div><span class="tiny-tag">OBSERVED</span></div>
        <div class="table-scroll limited">
          <table>
            <thead><tr><th>TIME</th><th>SEVERITY</th><th>SIGNATURE</th><th>NETWORK</th><th>SOURCE</th><th>DESTINATION</th><th>PROTOCOL</th><th>ACTION</th></tr></thead>
            <tbody>
              <For each={alerts.data()?.alerts || []}>
                {a => (
                  <tr>
                    <td><code>{clock(a.time)}</code></td>
                    <td><span class="zone-chip" classList={{ 'sev-high': a.severity <= 1 }}>{severity(a.severity)}</span></td>
                    <td><span class="rule-name plain">{a.signature}</span><small class="host-address">{a.category}</small></td>
                    <td>{a.network ? <span class="zone-chip">{a.network}</span> : <span class="muted-note">—</span>}</td>
                    <td><code>{a.source}</code><RuleLink subject={{ address: a.sourceAddress, peer: { address: a.destinationAddress }, service: serviceOf(a.protocol, a.destinationPort), direction: 'from' }} /></td>
                    <td><code>{a.destination}</code><RuleLink subject={{ address: a.destinationAddress, peer: { address: a.sourceAddress }, service: serviceOf(a.protocol, a.destinationPort), direction: 'to' }} /></td>
                    <td>{a.protocol}</td>
                    <td><span class={`action-badge ${/block|drop|reject/i.test(a.action) ? 'block' : 'allow'}`}>{/block|drop|reject/i.test(a.action) ? 'Dropped' : 'Alert only'}</span></td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
          <Show when={!alerts.data()?.alerts.length}><div class="empty">{alerts.error() || (ids().enabled ? 'No alerts recorded.' : 'Intrusion detection is off in this draft.')}</div></Show>
        </div>
      </section>
    </>
  );
}
