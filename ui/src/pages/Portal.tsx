import { createSignal, For, Show } from 'solid-js';
import { api } from '../api';
import { cfg, message, toast, update, zones } from '../store';
import { duration } from '../format';
import { Toggle, useLive, ZoneChecks } from '../ui';
import { RuleLink } from '../QuickRule';

export default function Portal() {
  const sessions = useLive('portalSessions');
  const [busy, setBusy] = createSignal('');
  const portal = () => cfg().portal;
  async function revoke(address: string) {
    setBusy(address);
    try { await api.portalRevoke(address); await sessions.refresh(); toast(`${address} must accept the portal again.`); } catch (e) { toast(`Could not revoke: ${message(e)}`); } finally { setBusy(''); }
  }
  return (
    <>
      <div class="page-grid">
        <section class="surface">
          <div class="section-title"><h2>Guest portal</h2><Toggle label="Guest portal" checked={portal().enabled} onChange={v => update(c => { c.portal.enabled = v; })} /></div>
          <p class="section-note">New devices on the chosen networks see a welcome page and must accept it before they can reach anything beyond the router. Firewall rules still decide what they can reach afterwards.</p>
          <span class="eyebrow">APPLIES TO</span>
          <ZoneChecks zones={zones().filter(z => z.kind === 'lan')} value={portal().networks} onChange={v => update(c => { c.portal.networks = v; })} />
          <Show when={portal().enabled && !portal().networks.length}><div class="connection-warning">The portal is on but no network uses it.</div></Show>
          <label class="field">Session length (minutes)
            <input inputmode="numeric" value={String(portal().sessionMinutes)} onInput={e => { const n = Number(e.currentTarget.value.replace(/\D/g, '')); update(c => { c.portal.sessionMinutes = Math.min(525600, n); }); }} />
            <small>After this long a device sees the welcome page again.</small>
          </label>
        </section>
        <section class="surface">
          <div class="section-title"><h2>Welcome page</h2><span class="tiny-tag">SHOWN TO GUESTS</span></div>
          <label class="field">Title<input maxlength={80} value={portal().title} onInput={e => update(c => { c.portal.title = e.currentTarget.value; })} /></label>
          <label class="field">Message<textarea rows={4} maxlength={2000} value={portal().message} onInput={e => update(c => { c.portal.message = e.currentTarget.value; })} /></label>
          <label class="field">Access code (optional)
            <input maxlength={64} autocomplete="off" placeholder="No code — accepting the terms is enough" value={portal().passphrase || ''} onInput={e => update(c => { const v = e.currentTarget.value; if (v) c.portal.passphrase = v; else delete c.portal.passphrase; })} />
            <small>When set, guests must type this shared code. It is stored in the configuration in plain text.</small>
          </label>
        </section>
      </div>
      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Active sessions</h2><span class="count-badge">{sessions.data()?.sessions.length ?? 0}</span></div><span class="tiny-tag">OBSERVED</span></div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>DEVICE ADDRESS</th><th>TIME LEFT</th><th /></tr></thead>
            <tbody>
              <For each={sessions.data()?.sessions || []}>
                {s => <tr><td><code>{s.address}</code><RuleLink subject={{ address: s.address, direction: 'from' }} /></td><td>{duration(s.secondsLeft)}</td><td><button class="text-button" disabled={busy() === s.address} onClick={() => revoke(s.address)}>{busy() === s.address ? 'Revoking…' : 'Revoke'}</button></td></tr>}
              </For>
            </tbody>
          </table>
          <Show when={!sessions.data()?.sessions.length}><div class="empty">{sessions.error() || 'No guests are signed in.'}</div></Show>
        </div>
      </section>
    </>
  );
}
