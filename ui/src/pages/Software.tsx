import { createSignal, For, Match, onCleanup, Show, Switch } from 'solid-js';
import { ArrowUpCircle, Check, RefreshCw, RotateCcw } from 'lucide-solid';
import { api, type UpdateResult } from '../api';
import { message, pending, refreshUpdateInfo, session, setUpdating, updateInfo } from '../store';
import { Modal } from '../ui';

type Phase =
  | { step: 'idle' }
  | { step: 'confirm'; rollback: boolean }
  | { step: 'working'; rollback: boolean }
  | { step: 'restarting'; result: UpdateResult }
  | { step: 'done'; result: UpdateResult }
  | { step: 'stuck'; result: UpdateResult };

const RESTART_WAIT_MS = 90_000;

const when = (unix: number) => (unix ? new Date(unix * 1000).toLocaleString() : 'never');

/** The "Software" card on the System page: check for, install and undo Lignite updates. */
export default function Software() {
  const [phase, setPhase] = createSignal<Phase>({ step: 'idle' });
  const [checking, setChecking] = createSignal(false);
  const [error, setError] = createSignal('');
  let timer: ReturnType<typeof setInterval> | undefined;
  onCleanup(() => { clearInterval(timer); setUpdating(false); });

  const info = updateInfo;
  const target = () => (phase().step === 'confirm' && (phase() as { rollback: boolean }).rollback ? info()?.previous : info()?.latest) || '';

  async function check() {
    setChecking(true);
    setError('');
    try { await refreshUpdateInfo(true); } catch (e) { setError(message(e)); } finally { setChecking(false); }
  }

  /** The daemon restarts on the new binary; wait until it answers with the new version. */
  function waitForRestart(result: UpdateResult) {
    const started = Date.now();
    setPhase({ step: 'restarting', result });
    timer = setInterval(async () => {
      try {
        const now = await api.session();
        if (now.version === result.to) {
          clearInterval(timer);
          setPhase({ step: 'done', result });
          return;
        }
      } catch { /* not back yet */ }
      if (Date.now() - started > RESTART_WAIT_MS) {
        clearInterval(timer);
        setPhase({ step: 'stuck', result });
      }
    }, 2000);
  }

  async function run(rollback: boolean) {
    setError('');
    setPhase({ step: 'working', rollback });
    setUpdating(true);
    try {
      const result = rollback ? await api.updateRollback() : await api.update();
      if (result.restarting) waitForRestart(result);
      else { setUpdating(false); setPhase({ step: 'done', result }); }
    } catch (e) {
      setUpdating(false);
      setPhase({ step: 'idle' });
      setError(message(e));
    }
  }

  const close = () => { setUpdating(false); setPhase({ step: 'idle' }); void refreshUpdateInfo().catch(() => {}); };

  return (
    <section class="surface span-2">
      <div class="section-title"><h2>Software</h2><span class="tiny-tag">{info()?.updateAvailable ? 'UPDATE AVAILABLE' : 'LIGNITE'}</span></div>
      <div class="health-line"><span>Installed version</span><b>{info()?.current || session()?.version || '—'}</b></div>
      <div class="health-line"><span>Newest release</span><b classList={{ amber: !!info()?.updateAvailable }}>{info()?.latest || (info()?.error ? 'Could not check' : '—')}</b></div>
      <div class="health-line"><span>Release source</span><b>{info()?.source || '—'}</b></div>
      <div class="health-line"><span>Last checked</span><b>{info() ? when(info()!.checkedAt) : '—'}</b></div>
      <Show when={info()?.previous}><div class="health-line"><span>Kept from before the last update</span><b>{info()!.previous}</b></div></Show>
      <Show when={info()?.error && !error()}><p class="connection-warning">The router could not check for a newer release: {info()!.error}</p></Show>
      <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
      <div class="button-row">
        <button class="button" disabled={checking()} onClick={check}><RefreshCw size={14} />{checking() ? 'Checking…' : 'Check for updates'}</button>
        <Show when={info()?.updateAvailable}><button class="button primary" onClick={() => setPhase({ step: 'confirm', rollback: false })}><ArrowUpCircle size={14} />Update to {info()!.latest}</button></Show>
        <Show when={info()?.previous}><button class="button" onClick={() => setPhase({ step: 'confirm', rollback: true })}><RotateCcw size={14} />Return to {info()!.previous}</button></Show>
      </div>
      <p class="section-note">An update replaces the Lignite program and restarts this console. Your network keeps running throughout: the firewall, DHCP and DNS are separate services. The same can be done on the router with <code>lignite update</code>.</p>

      <Switch>
        <Match when={phase().step === 'confirm'}>
          <Modal title={(phase() as { rollback: boolean }).rollback ? `Return to version ${target()}?` : `Update to version ${target()}?`} onClose={() => setPhase({ step: 'idle' })}>
            <p>The router {(phase() as { rollback: boolean }).rollback ? 'switches back to the version it kept from before the last update' : 'downloads the release, checks its checksum, and makes sure the new version runs and accepts the current configuration before installing it'}. The console then restarts and you will need to sign in again.</p>
            <Show when={pending()}><div class="connection-warning">You have changes that are not applied yet. They are lost when the console reloads; apply or export them first.</div></Show>
            <div class="modal-actions">
              <button class="button" onClick={() => setPhase({ step: 'idle' })}>Cancel</button>
              <button class="button primary" onClick={() => run((phase() as { rollback: boolean }).rollback)}><ArrowUpCircle size={14} />{(phase() as { rollback: boolean }).rollback ? 'Switch back' : 'Install update'}</button>
            </div>
          </Modal>
        </Match>
        <Match when={phase().step === 'working'}>
          <Modal title={(phase() as { rollback: boolean }).rollback ? 'Switching version…' : 'Installing update…'}>
            <p>Downloading and checking the release. This usually takes less than a minute. Keep this page open.</p>
          </Modal>
        </Match>
        <Match when={phase().step === 'restarting'}>
          <Modal title="Restarting the console…">
            <p>Version {(phase() as { result: UpdateResult }).result.to} is installed. Waiting for the management service to come back. Your network is not affected.</p>
            <Steps log={(phase() as { result: UpdateResult }).result.log} />
          </Modal>
        </Match>
        <Match when={phase().step === 'done'}>
          <Modal title={(phase() as { result: UpdateResult }).result.restarting ? `Lignite ${(phase() as { result: UpdateResult }).result.to} is running` : 'Nothing was changed'} onClose={(phase() as { result: UpdateResult }).result.restarting ? undefined : close}>
            <Steps log={(phase() as { result: UpdateResult }).result.log} />
            <Show when={(phase() as { result: UpdateResult }).result.restarting} fallback={<div class="modal-actions"><button class="button primary" onClick={close}>Close</button></div>}>
              <p>The console needs to reload to pick up the new version, and you will be asked to sign in again.</p>
              <div class="modal-actions"><button class="button primary" onClick={() => location.reload()}><Check size={14} />Reload console</button></div>
            </Show>
          </Modal>
        </Match>
        <Match when={phase().step === 'stuck'}>
          <Modal title="The console has not come back">
            <p>Version {(phase() as { result: UpdateResult }).result.to} was installed, but the management service did not answer within {RESTART_WAIT_MS / 1000} seconds. Your network keeps running on its current configuration.</p>
            <p>On the router's own terminal or over SSH, look at <code>systemctl status lignite</code>. To go back to version {(phase() as { result: UpdateResult }).result.from}, run <code>lignite update --rollback</code>.</p>
            <div class="modal-actions"><button class="button primary" onClick={() => location.reload()}><RefreshCw size={14} />Try reloading</button></div>
          </Modal>
        </Match>
      </Switch>
    </section>
  );
}

function Steps(props: { log: string[] }) {
  return <ul class="update-steps"><For each={props.log}>{line => <li><Check size={12} />{line}</li>}</For></ul>;
}
