import { createSignal, For, Show } from 'solid-js';
import { Cpu, Download, RefreshCw, RotateCcw, TriangleAlert } from 'lucide-solid';
import { api } from '../api';
import { applied, message, setPage, toast } from '../store';
import { Modal, useLive } from '../ui';
import { dateTime } from '../format';
import { canInstall, osFamily, updateChange, updatesHeadline, type OsStatus } from '../os';

/**
 * The page of the Operating system plugin: what the router runs on, and its
 * package updates. Everything shown comes from the plugin's status; the two
 * buttons are its two actions, which start a job on the router and return.
 */
export default function Os() {
  const all = useLive('pluginStatus');
  const running = () => !!applied()?.plugins.os?.enabled;
  const status = (): OsStatus | null => { const s = all.data()?.os; return s && !s.error ? (s as OsStatus) : null; };
  const problem = () => all.error() || all.data()?.os?.error || '';
  const [busy, setBusy] = createSignal(''), [confirm, setConfirm] = createSignal(false);
  const now = () => Date.now() / 1000;
  const headline = () => updatesHeadline(status()!, now());

  async function press(action: 'check' | 'upgrade') {
    setBusy(action); setConfirm(false);
    try {
      await api.pluginAction('os', action);
      toast(action === 'upgrade' ? 'Installing updates. This page shows how it goes.' : 'Looking for updates.');
      await all.refresh();
    } catch (e) {
      toast(`${action === 'upgrade' ? 'Could not start installing' : 'Could not look for updates'}: ${message(e)}`);
    } finally {
      setBusy('');
    }
  }
  const fact = (name: string, value: any, note?: any) => <div class="health-line"><span>{name}</span><b>{value}{note}</b></div>;

  return (
    <div class="page-grid">
      <Show when={status()} fallback={
        <section class="surface"><div class="section-title"><h2>Operating system</h2><span class="tiny-tag">{running() ? 'ON' : 'NOT APPLIED YET'}</span></div>
          <p class="section-note">{!running() ? 'This plugin is switched on in your draft. Review & apply to put it into effect; it then reports what the router runs on.' : problem() || 'Asking the router…'}</p></section>
      }>
        {s => (
          <>
            <section class="surface">
              <div class="section-title"><h2>This router</h2><span class="tiny-tag">{s().os.recognised ? 'RECOGNISED SYSTEM' : 'UNKNOWN SYSTEM'}</span></div>
              <div class="os-headline"><span class="os-mark"><Cpu size={22} /></span><div><strong>{s().os.name}</strong><small>{[osFamily(s().os.kind), s().arch.name, s().hardware].filter(Boolean).join(' · ')}</small></div></div>
              {fact('System', osFamily(s().os.kind), <Show when={s().os.version || s().os.codename}><small class="host-address">{[s().os.version && `version ${s().os.version}`, s().os.codename].filter(Boolean).join(' · ')}</small></Show>)}
              {fact('Architecture', s().arch.name, <small class="host-address">{s().arch.machine} · {s().arch.bits}-bit</small>)}
              {fact('Kernel', s().kernel || '—')}
              {fact('Hardware', s().hardware || 'It does not say')}
              {fact('Package manager', s().os.packager || 'Neither apt nor pacman', <Show when={s().packages.installed}><small class="host-address">{s().packages.installed} packages installed</small></Show>)}
              {fact('Lignite', s().lignite.version, <small class="host-address">built for {s().lignite.builtFor}</small>)}
              <Show when={s().os.note}><p class="section-note">{s().os.note}</p></Show>
            </section>

            <section class="surface">
              <div class="section-title"><h2>Package updates</h2>
                <div class="title-actions">
                  <button class="button" disabled={!!busy() || !!s().job || !s().os.packager} onClick={() => void press('check')}><RefreshCw size={14} />{busy() === 'check' ? 'Starting…' : 'Check for updates'}</button>
                  <button class="button primary" disabled={!!busy() || !canInstall(s())} onClick={() => setConfirm(true)}><Download size={14} />{s().packages.updates.length ? `Install ${s().packages.updates.length} ${s().packages.updates.length === 1 ? 'update' : 'updates'}` : 'Install updates'}</button>
                </div>
              </div>
              <div class={`os-state ${headline().tone}`} role="status"><span class="os-dot" /><div><strong>{headline().text}</strong><small>{headline().detail}</small></div></div>
              <Show when={s().restart}>
                <div class="warning-card"><div><TriangleAlert size={15} /><strong>A restart would finish an update</strong></div><p>{s().restart}</p><button onClick={() => setPage('System')}><RotateCcw size={13} /> Restart from System</button></div>
              </Show>
              <Show when={s().packages.updates.length}>
                <div class="table-scroll">
                  <table>
                    <thead><tr><th>PACKAGE</th><th>INSTALLED → NEW</th></tr></thead>
                    <tbody><For each={s().packages.updates}>{u => <tr><td><span class="rule-name">{u.name}</span></td><td><code>{updateChange(u)}</code></td></tr>}</For></tbody>
                  </table>
                </div>
              </Show>
              <Show when={s().packages.last}>
                <p class="section-note">{s().packages.last!.kind === 'upgrade' ? 'Last installation' : 'Last look'}: {dateTime(s().packages.last!.time)}. {s().packages.last!.summary}</p>
              </Show>
              <Show when={s().log.length}>
                <details class="os-log" open={!!s().job || (!!s().packages.last && !s().packages.last!.ok)}><summary>What the package manager said</summary><pre class="code-block" tabindex="0">{s().log.join('\n')}</pre></details>
              </Show>
              <p class="section-note">Checking only looks; nothing is installed until you say so. Installing brings every package to its newest version, the way {s().os.packager === 'pacman' ? 'pacman -Syu' : 'apt upgrade'} does. Configuration files that Lignite or you have changed are kept as they are. The router keeps routing meanwhile, though a service whose package is updated restarts for a moment, and a new kernel is used from the next restart.</p>
            </section>
          </>
        )}
      </Show>
      <Show when={confirm() && status()}>
        <Modal title="Install updates?" onClose={() => setConfirm(false)} intro={`${status()!.packages.updates.length} ${status()!.packages.updates.length === 1 ? 'package' : 'packages'} will be brought to the newest version.`}>
          <p>The router keeps running while this happens. A service whose package is updated restarts for a moment, which can interrupt connections briefly. If a new kernel is among the updates, it is used from the next restart, which you choose the time of.</p>
          <p class="muted-note">This can take several minutes and carries on if you close this page.</p>
          <div class="modal-actions"><button class="button" onClick={() => setConfirm(false)}>Not now</button><button class="button primary" onClick={() => void press('upgrade')}>Install updates</button></div>
        </Modal>
      </Show>
    </div>
  );
}
