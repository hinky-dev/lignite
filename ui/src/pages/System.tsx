import { createSignal, For, Show } from 'solid-js';
import { Check, Download, LogOut, Upload } from 'lucide-solid';
import type { Config } from '../api';
import { applyState } from '../ApplyFlow';
import { applied, cfg, chooseScheme, logout, meta, pending, scheme, session, setDraft, status, toast, update } from '../store';
import { SCHEME_INFO, SCHEMES } from '../schemes';
import { bytes, duration } from '../format';
import { download } from '../ui';
import { carryOver } from '../plugins';
import { interfaceProblem, interfacesText, parseInterfaces } from '../management';
import Ports from './Ports';
import Services from './Services';
import Power from './Power';
import Software from './Software';
import SshKeys from './SshKeys';

export function exportConfig() {
  download(`lignite-${cfg().system.hostname || 'router'}.json`, JSON.stringify(cfg(), null, 2));
}

const sections = ['system', 'networks', 'hosts', 'rules', 'firewall', 'dns', 'vpn', 'ids', 'samba', 'portal', 'plugins'] as const;

export default function System() {
  let picker!: HTMLInputElement;
  const [error, setError] = createSignal('');
  const sys = () => cfg().system;
  const port = (key: 'adminPort' | 'sshPort') => (e: InputEvent & { currentTarget: HTMLInputElement }) => {
    const n = Number(e.currentTarget.value.replace(/\D/g, '').slice(0, 5));
    update(c => { c.system[key] = n; });
  };
  async function importConfig(file: File | undefined) {
    setError('');
    if (!file) return;
    try {
      const data = JSON.parse(await file.text());
      // An export from before plugins keeps Tor's settings where they used to be.
      const config = carryOver(data && typeof data === 'object' && 'config' in data ? data.config : data) as Config;
      if (!config || typeof config !== 'object' || !Array.isArray(config.networks) || !Array.isArray(config.rules)) throw new Error('This file is not a Lignite configuration.');
      const base = applied() || cfg();
      // Sections missing from an older or partial export keep their current values.
      const merged = structuredClone(base) as Record<string, unknown>;
      for (const key of sections) if (key in config) merged[key] = structuredClone((config as Record<string, unknown>)[key]);
      setDraft(merged as unknown as Config);
      toast('Imported as a draft. Review & apply to activate it.');
    } catch (e) {
      setError(e instanceof SyntaxError ? 'This file is not valid JSON.' : e instanceof Error ? e.message : String(e));
    } finally { picker.value = ''; }
  }
  return (
    <div class="page-grid">
      <section class="surface">
        <div class="section-title"><h2>Identity</h2><span class="tiny-tag">ROUTER</span></div>
        <div class="form-grid plain">
          <label class="field">Host name<input maxlength={63} value={sys().hostname} onInput={e => update(c => { c.system.hostname = e.currentTarget.value.toLowerCase().replace(/[^a-z0-9-]/g, ''); })} /></label>
          <label class="field">Local domain<input maxlength={253} value={sys().domain} onInput={e => update(c => { c.system.domain = e.currentTarget.value.toLowerCase().replace(/[^a-z0-9.-]/g, ''); })} /><small>Devices are reachable as name.{sys().domain || 'lan'}</small></label>
        </div>
      </section>
      <section class="surface">
        <div class="section-title"><h2>Management access</h2><span class="tiny-tag">PORTS</span></div>
        <div class="form-grid plain">
          <label class="field">Console port (HTTPS)<input inputmode="numeric" value={String(sys().adminPort)} onInput={port('adminPort')} /></label>
          <label class="field">SSH port<input inputmode="numeric" value={String(sys().sshPort)} onInput={port('sshPort')} /></label>
        </div>
        <label class="field">Also let in from these interfaces
          <input
            placeholder="none"
            spellcheck={false}
            autocapitalize="off"
            value={interfacesText(sys().managementInterfaces)}
            onChange={e => {
              const names = parseInterfaces(e.currentTarget.value);
              update(c => { if (names.length) c.system.managementInterfaces = names; else delete c.system.managementInterfaces; });
              e.currentTarget.value = interfacesText(names);
            }}
          />
          <small>For an interface that is not one of the networks here, such as the Wi-Fi link this machine was set up over (<code>wlan0</code>). Lignite does not configure it; it only lets SSH, the console and ping in through it.</small>
        </label>
        <For each={(sys().managementInterfaces || []).map(n => interfaceProblem(n, cfg().networks, cfg().vpn?.wireguard || [])).filter(Boolean)}>{problem => <div class="connection-warning">{problem}</div>}</For>
        <Show when={sys().adminPort !== applied()?.system.adminPort}><div class="connection-warning">After applying, this console moves to port {sys().adminPort}. Open the new address and confirm there before the rollback countdown ends.</div></Show>
        <p class="section-note">Which networks may reach the console and SSH is set per network on the Networks page. The SSH port here only opens the firewall; the SSH server’s own port is configured on the router. Keys that may log in are listed under SSH keys below.</p>
      </section>
      <section class="surface">
        <div class="section-title"><h2>Configuration</h2><span class="tiny-tag">{pending() ? 'DRAFT DIFFERS' : 'IN SYNC'}</span></div>
        <div class="health-line"><span>State</span><b classList={{ amber: !meta().applied }}>{applyState()}</b></div>
        <div class="health-line"><span>Saved generation</span><b>{meta().generation ?? '—'}</b></div>
        <div class="health-line"><span>This draft</span><b classList={{ amber: pending() }}>{pending() ? 'Has unapplied changes' : 'Matches the router'}</b></div>
        <div class="button-row">
          <button class="button" onClick={exportConfig}><Download size={14} />Export draft as JSON</button>
          <button class="button" onClick={() => picker.click()}><Upload size={14} />Import configuration…</button>
          <input ref={picker} type="file" accept="application/json,.json" hidden onChange={e => importConfig(e.currentTarget.files?.[0])} />
        </div>
        <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
        <p class="section-note">An imported file replaces your draft; nothing changes on the router until you review and apply it. Exports include the guest portal access code if one is set.</p>
      </section>
      <section class="surface">
        <div class="section-title"><h2>This router</h2><span class="tiny-tag">OBSERVED</span></div>
        <div class="health-line"><span>Lignite version</span><b>{status()?.system.version || session()?.version || '—'}</b></div>
        <div class="health-line"><span>Running host name</span><b>{status()?.system.hostname || session()?.hostname || '—'}</b></div>
        <div class="health-line"><span>Uptime</span><b>{status() ? duration(status()!.system.uptimeSecs) : '—'}</b></div>
        <div class="health-line"><span>Load (1 min) · CPUs</span><b>{status() ? `${status()!.system.load1.toFixed(2)} · ${status()!.system.cpuCount}` : '—'}</b></div>
        <div class="health-line"><span>Memory in use</span><b>{status() ? `${bytes((status()!.system.memTotalKb - status()!.system.memAvailableKb) * 1024)} of ${bytes(status()!.system.memTotalKb * 1024)}` : '—'}</b></div>
        <Show when={!session()?.demo}><div class="button-row"><button class="button" onClick={logout}><LogOut size={14} />Log out</button></div></Show>
      </section>
      <Services />
      <Ports />
      <section class="surface span-2">
        <div class="section-title"><h2>Appearance</h2><span class="tiny-tag">THIS BROWSER</span></div>
        <div class="scheme-grid" role="radiogroup" aria-label="Colour scheme">
          <For each={SCHEMES}>{id => {
            const s = SCHEME_INFO[id];
            return (
              <button type="button" role="radio" class="scheme-card" aria-checked={scheme() === id} onClick={() => chooseScheme(id)}>
                <div class="scheme-sample" style={{ background: s.sidebar }} aria-hidden="true">
                  <span class="scheme-mark" style={{ 'background-image': s.markBlend }}>◈</span><span style={{ 'background-image': s.wordBlend }}>lignite</span>
                </div>
                <div class="scheme-swatches" aria-hidden="true"><For each={s.colours}>{c => <i style={{ background: c }} />}</For></div>
                <strong>{s.name}<Show when={scheme() === id}><Check size={14} /></Show></strong>
                <small>{s.summary}</small>
              </button>
            );
          }}</For>
        </div>
        <p class="section-note">A colour scheme changes the console's colours, the mark and the network map. It is kept in this browser, not on the router, and so is the choice of light or dark, made with the switch at the top right.</p>
      </section>
      <SshKeys />
      <Software />
      <Power />
    </div>
  );
}
