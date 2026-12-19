import { createSignal, Match, onCleanup, Show, Switch } from 'solid-js';
import { Power as PowerIcon, RefreshCw, RotateCw } from 'lucide-solid';
import { api } from '../api';
import { message, pending, setUpdating } from '../store';
import { Modal } from '../ui';

type Action = 'reboot' | 'poweroff';
type Phase =
  | { step: 'idle' }
  | { step: 'confirm'; action: Action }
  | { step: 'sending'; action: Action }
  | { step: 'restarting' }
  | { step: 'back' }
  | { step: 'stuck' }
  | { step: 'off' }
  | { step: 'demo'; action: Action };

const RESTART_WAIT_MS = 5 * 60_000;

/** The "Power" card on the System page: restart or shut down the whole router. */
export default function Power() {
  const [phase, setPhase] = createSignal<Phase>({ step: 'idle' });
  const [error, setError] = createSignal('');
  let timer: ReturnType<typeof setInterval> | undefined;
  onCleanup(() => { clearInterval(timer); setUpdating(false); });
  const action = () => (phase() as { action: Action }).action;

  /** A restart is over once the router has stopped answering and then answers again. */
  function waitForRestart() {
    const started = Date.now();
    let wentDown = false;
    setPhase({ step: 'restarting' });
    timer = setInterval(async () => {
      try {
        await api.session();
        if (wentDown) { clearInterval(timer); setPhase({ step: 'back' }); return; }
      } catch { wentDown = true; }
      if (Date.now() - started > RESTART_WAIT_MS) { clearInterval(timer); setPhase({ step: 'stuck' }); }
    }, 3000);
  }

  async function run(a: Action) {
    setError('');
    setPhase({ step: 'sending', action: a });
    setUpdating(true);
    try {
      const result = await api.power(a);
      if (!result.scheduled) { setUpdating(false); setPhase({ step: 'demo', action: a }); }
      else if (a === 'reboot') waitForRestart();
      else setPhase({ step: 'off' });
    } catch (e) {
      setUpdating(false);
      setPhase({ step: 'idle' });
      setError(message(e));
    }
  }

  return (
    <section class="surface">
      <div class="section-title"><h2>Power</h2><span class="tiny-tag">WHOLE ROUTER</span></div>
      <p class="section-note">Restarting or powering off stops routing, DHCP and DNS for every device on your networks until the router is running again.</p>
      <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
      <div class="button-row">
        <button class="button" onClick={() => setPhase({ step: 'confirm', action: 'reboot' })}><RotateCw size={14} />Restart router</button>
        <button class="button danger" onClick={() => setPhase({ step: 'confirm', action: 'poweroff' })}><PowerIcon size={14} />Power off</button>
      </div>

      <Switch>
        <Match when={phase().step === 'confirm'}>
          <Modal title={action() === 'reboot' ? 'Restart the router?' : 'Power off the router?'} onClose={() => setPhase({ step: 'idle' })}>
            <p>{action() === 'reboot'
              ? 'Every device loses its connection for a minute or two while the router restarts. The applied configuration comes back by itself.'
              : 'Every device loses its connection, and the router stays off. Someone has to press its power button to start it again; it cannot be turned on from here.'}</p>
            <Show when={pending()}><div class="connection-warning">You have changes that are not applied yet. They are lost when the console reloads; apply or export them first.</div></Show>
            <div class="modal-actions">
              <button class="button" onClick={() => setPhase({ step: 'idle' })}>Cancel</button>
              <button class="button primary" onClick={() => run(action())}>{action() === 'reboot' ? <RotateCw size={14} /> : <PowerIcon size={14} />}{action() === 'reboot' ? 'Restart now' : 'Power off now'}</button>
            </div>
          </Modal>
        </Match>
        <Match when={phase().step === 'sending'}>
          <Modal title={action() === 'reboot' ? 'Restarting…' : 'Powering off…'}><p>Telling the router.</p></Modal>
        </Match>
        <Match when={phase().step === 'restarting'}>
          <Modal title="The router is restarting…">
            <p>Waiting for it to come back. This usually takes one to two minutes. Keep this page open.</p>
          </Modal>
        </Match>
        <Match when={phase().step === 'back'}>
          <Modal title="The router is back">
            <p>It restarted and is answering again. Reload the console and sign in to continue.</p>
            <div class="modal-actions"><button class="button primary" onClick={() => location.reload()}><RefreshCw size={14} />Reload console</button></div>
          </Modal>
        </Match>
        <Match when={phase().step === 'stuck'}>
          <Modal title="The router has not come back">
            <p>It has not answered for {RESTART_WAIT_MS / 60_000} minutes. If your own device is connected through the router it may simply need to reconnect; otherwise check the router's screen.</p>
            <div class="modal-actions"><button class="button primary" onClick={() => location.reload()}><RefreshCw size={14} />Try reloading</button></div>
          </Modal>
        </Match>
        <Match when={phase().step === 'off'}>
          <Modal title="The router is powering off">
            <p>It shuts down in a few seconds and stays off. Press its power button to start it again. You can close this page.</p>
          </Modal>
        </Match>
        <Match when={phase().step === 'demo'}>
          <Modal title="Nothing was changed" onClose={() => setPhase({ step: 'idle' })}>
            <p>Demo mode: the router was not {action() === 'reboot' ? 'restarted' : 'powered off'}.</p>
            <div class="modal-actions"><button class="button primary" onClick={() => setPhase({ step: 'idle' })}>Close</button></div>
          </Modal>
        </Match>
      </Switch>
    </section>
  );
}
