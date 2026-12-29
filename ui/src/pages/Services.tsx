// The services Lignite runs on this router, on the System page: whether each is running and for how long,
// and a way to restart one. A restart that interrupts something asks first and says what.
import { createSignal, For, onCleanup, Show } from 'solid-js';
import { api } from '../api';
import { message, toast } from '../store';
import { Modal, useLive } from '../ui';
import { actionWords, runningFor, stateWords, trouble, type Service } from '../services';

export default function Services() {
  const live = useLive('services');
  const [busy, setBusy] = createSignal('');
  const [asking, setAsking] = createSignal<Service | null>(null);
  const [problem, setProblem] = createSignal('');
  const services = () => live.data()?.services || [];
  // The running times move on by themselves between what the router says.
  const [now, setNow] = createSignal(Date.now() / 1000);
  const clock = setInterval(() => setNow(Date.now() / 1000), 15_000);
  onCleanup(() => clearInterval(clock));

  async function restart(s: Service) {
    setAsking(null); setProblem(''); setBusy(s.unit);
    try {
      const done = await api.restartService(s.unit);
      toast(done.done);
      setNow(Date.now() / 1000);
      await live.refresh();
    } catch (e) {
      // Restarting Lignite itself ends the connection the answer would have come over.
      if (s.unit === 'lignite.service') toast('Lignite is restarting. The console reconnects by itself.');
      else setProblem(message(e));
    } finally { setBusy(''); }
  }

  return (
    <section class="surface span-2 rule-surface">
      <div class="section-title"><div class="rule-title"><h2>Services</h2><span class="count-badge">{services().length}</span></div><span class="tiny-tag">{trouble(services()) ? 'NEEDS A LOOK' : 'ALL RUNNING'}</span></div>
      <Show when={trouble(services())}><p class="connection-error padded-note" role="alert">{trouble(services())}</p></Show>
      <Show when={problem()}><p class="connection-error padded-note" role="alert">{problem()}</p></Show>
      <Show when={services().length} fallback={<p class="section-note padded">{live.error() || 'Asking the router about its services…'}</p>}>
        <div class="table-scroll">
          <table class="services-table">
            <thead><tr><th>SERVICE</th><th>STATE</th><th>RUNNING FOR</th><th /></tr></thead>
            <tbody>
              <For each={services()}>{s => (
                <tr>
                  <td><span class="rule-name">{s.name}</span><small class="host-address">{s.what}</small></td>
                  <td><span class="up-badge" classList={{ down: stateWords(s.state).tone === 'down', pending: stateWords(s.state).tone === 'pending' }}>{stateWords(s.state).text}</span></td>
                  <td>{runningFor(s.since, now())}</td>
                  <td class="row-actions"><button class="text-button" disabled={!!busy() || s.state === 'missing'} title={`systemd unit ${s.unit}`} onClick={() => (s.caution ? setAsking(s) : void restart(s))}>{actionWords(s, busy() === s.unit)}</button></td>
                </tr>
              )}</For>
            </tbody>
          </table>
        </div>
      </Show>
      <p class="section-note padded">Only what this router has in use is listed. A drive that is mounted or unmounted restarts the services that serve folders on it by itself; see Drives.</p>
      <Show when={asking()}>{s => (
        <Modal title={`Restart ${s().name}?`} intro={s().caution!} onClose={() => setAsking(null)}>
          <div class="modal-actions">
            <button class="button" onClick={() => setAsking(null)}>Leave it running</button>
            <button class="button primary" onClick={() => void restart(s())}>Restart</button>
          </div>
        </Modal>
      )}</Show>
    </section>
  );
}
