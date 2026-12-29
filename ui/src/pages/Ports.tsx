// The sockets on the router's own case, on the System page: a picture of the case to turn around, what is
// plugged into each socket and how fast it runs, and a way to say which face of the case a socket is on.
import { createMemo, createSignal, For, Show } from 'solid-js';
import { api } from '../api';
import { cfg } from '../store';
import { useLive } from '../ui';
import RouterCase from '../RouterCase';
import { behindAll, deviceKindName, PANELS, panelName, socketViews, speedWords, tally, type Panel, type SocketView } from '../ports';

export default function Ports() {
  const live = useLive('systemPorts');
  const [selected, setSelected] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal('');
  const ports = () => live.data()?.ports ?? null;
  const views = createMemo(() => socketViews(ports()));
  const counts = () => tally(views());
  const chosen = () => views().find(v => v.id === selected());
  /** The networks carried by an interface, by name. */
  const networksOn = (name: string | null) => (name ? (cfg()?.networks || []).filter(n => n.interface === name).map(n => n.name) : []);
  const where = (s: SocketView) => (s.face === 'shelf' ? 'Not known' : `${panelName(s.face)}${s.placedBy === 'assumed' ? ' (assumed)' : s.placedBy === 'firmware' ? ' (firmware says)' : ''}`);

  async function place(id: string, panel: Panel | null) {
    if (busy()) return;
    setBusy(true); setProblem('');
    try { await api.placeSocket(id, panel); await live.refresh(); } catch (e) { setProblem(e instanceof Error ? e.message : String(e)); } finally { setBusy(false); }
  }

  return (
    <section class="surface span-2">
      <div class="section-title"><h2>Ports</h2><span class="tiny-tag">{ports()?.model ? ports()!.model!.toUpperCase() : 'THIS ROUTER'}</span></div>
      <Show when={ports()} fallback={<p class="section-note">{live.error() || 'Looking at the router’s sockets…'}</p>}>
        <p class="section-note ports-summary">
          {counts().usb} USB {counts().usb === 1 ? 'socket' : 'sockets'}, {counts().usbUsed} in use; {counts().usbFast} of them USB 3.
          <Show when={counts().slow}> <b class="amber">{counts().slow === 1 ? 'One device' : `${counts().slow} devices`} would be faster in another socket.</b></Show>
          <Show when={counts().unplaced}> {counts().unplaced === 1 ? 'One socket has' : `${counts().unplaced} sockets have`} no known place on the case yet.</Show>
        </p>
        <div class="ports-layout">
          <RouterCase sockets={views()} selected={selected()} onSelect={setSelected} />
          <aside class="socket-detail" aria-live="polite">
            <Show when={chosen()} fallback={<>
              <h3>Pick a socket</h3>
              <p>Click a socket on the case or in the list to see what is in it and how fast it runs.</p>
              <p>A socket with a plug standing out of it is in use. A blue insert marks USB 3, a white one USB 2.0.</p>
              <p>Not sure which socket is which? Plug something in and watch which one lights up, then say which face of the case it is on.</p>
            </>}>
              {s => <>
                <h3><i class={`socket-state ${s().state}`} />{s().name}</h3>
                <p>{s().standard}</p>
                <p><b>{s().holds}</b><Show when={s().device?.vendor && s().device!.vendor !== s().device!.name}> · {s().device!.vendor}</Show></p>
                <Show when={s().advice}><p class="socket-advice">{s().advice}</p></Show>
                <Show when={s().device?.interfaces.length}><p>Network interface <code>{s().device!.interfaces.join(', ')}</code><Show when={networksOn(s().device!.interfaces[0]).length}>, carrying {networksOn(s().device!.interfaces[0]).join(', ')}</Show></p></Show>
                <Show when={s().interfaceName}><p><Show when={networksOn(s().interfaceName).length} fallback="No network uses this socket.">Carries {networksOn(s().interfaceName).join(', ')}.</Show></p></Show>
                <Show when={behindAll(s().device).length}>
                  <ul><For each={behindAll(s().device)}>{d => <li>{deviceKindName(d.kind)}: {d.name} at {speedWords(d.speedMbps)}</li>}</For></ul>
                </Show>
                <div>
                  <p class="detail-label">On the case, this socket is on the</p>
                  <div class="panel-choice" role="radiogroup" aria-label={`Where ${s().name} is on the case`}>
                    <For each={PANELS}>{p => <button type="button" role="radio" aria-checked={s().face === p && s().placedBy === 'you'} classList={{ suggested: s().face === p && s().placedBy !== 'you' }} disabled={busy()} onClick={() => place(s().id, p)}>{panelName(p)}</button>}</For>
                    <button type="button" role="radio" aria-checked={false} disabled={busy() || s().placedBy !== 'you'} onClick={() => place(s().id, null)}>Forget</button>
                  </div>
                  <Show when={s().placedBy === 'assumed'}><p class="detail-hint">Drawn on the back because that is where these usually are.</p></Show>
                  <Show when={s().placedBy === 'firmware'}><p class="detail-hint">The computer’s firmware says so. Say otherwise if it is wrong.</p></Show>
                </div>
                <Show when={problem()}><p class="connection-error" role="alert">{problem()}</p></Show>
              </>}
            </Show>
          </aside>
        </div>
        <div class="table-scroll">
          <table class="ports-table">
            <thead><tr><th>SOCKET</th><th>KIND</th><th>ON THE</th><th>PLUGGED IN</th></tr></thead>
            <tbody>
              <For each={views()}>{s => (
                <tr classList={{ 'picked-row': selected() === s.id }}>
                  <td><button type="button" class="text-button" aria-pressed={selected() === s.id} onClick={() => setSelected(selected() === s.id ? null : s.id)}><i class={`socket-state ${s.state}`} />{s.name}</button></td>
                  <td>{s.standard}</td>
                  <td>{where(s)}</td>
                  <td>{s.holds}<Show when={s.state === 'slow'}> <b class="amber">· faster in a USB 3 socket</b></Show></td>
                </tr>
              )}</For>
            </tbody>
          </table>
        </div>
        <Show when={ports()!.internal.length}>
          <p class="section-note">Inside the case: {ports()!.internal.map(d => `${d.name} at ${speedWords(d.speedMbps)}`).join(', ')}.</p>
        </Show>
        <p class="section-note">Read from what the kernel knows; nothing is probed. A USB controller gives one top speed for all its USB 3 sockets, so a socket may itself be slower than the figure shown. Where a socket is on the case is kept on the router.</p>
      </Show>
    </section>
  );
}
