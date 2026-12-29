import { createEffect, createSignal, For, Show } from 'solid-js';
import { HardDrive, Lock } from 'lucide-solid';
import { api, ApiError } from '../api';
import { message, setPage, toast } from '../store';
import { actions, destinationProblem, encryptionText, filesystemText, hardware, raidName, startingPoint, type Volume } from '../drives';
import { bytes } from '../format';
import { Modal, useLive } from '../ui';
import { afterMount, afterUnmount, usersSentence } from '../services';

/** A drive whose mount dialog should open as soon as this page shows it: set by the reminder on other pages. */
export const [mountRequest, setMountRequest] = createSignal<string | null>(null);

type Mounting = { volume: Volume; destination: string; passphrase: string; readOnly: boolean; remembered: boolean; busy: boolean; error: string };

export default function Drives() {
  const live = useLive('drives');
  const [mounting, setMounting] = createSignal<Mounting | null>(null);
  const [busy, setBusy] = createSignal('');
  const [problem, setProblem] = createSignal('');
  const volumes = () => live.data()?.volumes || [];
  const needsPassphrase = (v: Volume) => v.state === 'locked';

  function open(v: Volume) {
    setProblem('');
    setMounting({ volume: v, ...startingPoint(v), passphrase: '', busy: false, error: '' });
  }
  createEffect(() => {
    const wanted = mountRequest();
    const volume = wanted && volumes().find(v => v.device === wanted);
    if (!volume) return;
    setMountRequest(null);
    if (volume.state === 'locked' || volume.state === 'ready') open(volume);
  });
  const patch = (change: Partial<Mounting>) => setMounting(m => (m ? { ...m, ...change } : m));

  async function mount(e: SubmitEvent) {
    e.preventDefault();
    const m = mounting();
    if (!m || m.busy) return;
    const destination = m.destination.trim();
    const wrong = destinationProblem(destination);
    if (wrong) return patch({ error: wrong });
    if (needsPassphrase(m.volume) && !m.passphrase) return patch({ error: 'Enter the drive’s passphrase.' });
    patch({ busy: true, error: '' });
    try {
      const done = await api.mountDrive(m.volume.device, destination, needsPassphrase(m.volume) ? m.passphrase : undefined, m.readOnly);
      setMounting(null);
      toast(`${done.volume.name} is mounted at ${done.volume.mountpoint}.${afterMount(done.restarted)}`);
      if (done.problems?.length) setProblem(done.problems.join(' '));
      await live.refresh();
    } catch (err) {
      // A wrong passphrase leaves the dialog open with the field emptied, ready for another try.
      patch({ busy: false, error: message(err), passphrase: err instanceof ApiError && err.status === 422 ? '' : m.passphrase });
    }
  }

  async function act(v: Volume, what: 'unmount' | 'lock' | 'start') {
    setBusy(v.device); setProblem('');
    try {
      if (what === 'start') {
        await api.startArrays();
        toast('Asked the router to start the array.');
      } else {
        const done = await api.unmountDrive(v.device);
        toast((what === 'lock' || done.volume.state === 'locked' ? `${v.name} is ${what === 'lock' ? '' : 'unmounted and '}locked. It is safe to unplug.` : `${v.name} is unmounted. It is safe to unplug.`) + afterUnmount(done.stopped));
      }
      await live.refresh();
    } catch (err) { setProblem(`${v.name}: ${message(err)}`); } finally { setBusy(''); }
  }

  /** Restarts what serves folders on a drive: for after it was moved, or when a share looks empty. */
  async function restartUsers(v: Volume) {
    setBusy(v.device); setProblem('');
    try {
      const done = await api.restartDriveUsers(v.device);
      toast(`${done.restarted.join(' and ')} ${done.restarted.length === 1 ? 'was' : 'were'} restarted.`);
      if (done.problems.length) setProblem(done.problems.join(' '));
      await live.refresh();
    } catch (err) { setProblem(`${v.name}: ${message(err)}`); } finally { setBusy(''); }
  }

  return (
    <>
      <section class="surface">
        <div class="section-title"><div class="rule-title"><h2>Attached drives</h2><span class="count-badge">{volumes().length}</span></div></div>
        <Show when={problem()}><p class="connection-error" role="alert">{problem()}</p></Show>
        <div class="table-scroll">
          <table>
            <thead><tr><th>DRIVE</th><th>ENCRYPTION</th><th>FILESYSTEM</th><th>MOUNTED AT</th><th /></tr></thead>
            <tbody>
              <For each={volumes()}>
                {v => {
                  const enc = () => encryptionText(v);
                  return (
                    <tr>
                      <td class="drive-cell">
                        <span class="rule-name">{v.name}</span>
                        <small class="host-address">{[bytes(v.size), raidName(v.raid), hardware(v.disks)].filter(Boolean).join(' · ')}</small>
                        <small class="host-address"><code>{v.device}</code></small>
                      </td>
                      <td>{enc().tone === 'none' ? <span class="muted-note">{enc().text}</span> : <span class="up-badge" classList={{ pending: enc().tone === 'pending' }}><Show when={enc().tone === 'pending'}><Lock size={10} /> </Show>{enc().text}</span>}</td>
                      <td>{filesystemText(v)}</td>
                      <td>
                        <Show when={v.mountpoint} fallback={<>
                          <span class="muted-note" classList={{ "drive-note": !!v.note }}>{v.note || 'Not mounted'}</span>
                          <Show when={!v.note && v.remembered}><small class="host-address">Last at {v.remembered!.path}</small></Show>
                        </>}>
                          <code>{v.mountpoint}</code>
                          <small class="host-address">{[v.free != null ? `${bytes(v.free)} free` : '', v.readOnly ? 'read-only' : ''].filter(Boolean).join(' · ')}</small>
                          <Show when={v.users?.length}>
                            <small class="host-address drive-users">{usersSentence(v.users!)} <button class="text-button" disabled={busy() === v.device} onClick={() => restartUsers(v)}>Restart {v.users!.length === 1 ? 'it' : 'them'}</button></small>
                          </Show>
                        </Show>
                      </td>
                      <td class="row-actions">
                        <For each={actions(v)}>
                          {a => a === 'mount'
                            ? <button class="text-button" disabled={busy() === v.device} onClick={() => open(v)}>{needsPassphrase(v) ? 'Unlock & mount' : 'Mount'}</button>
                            : <button class="text-button" disabled={busy() === v.device} title={a === 'start' ? 'Start the RAID array this drive belongs to. The first time, the router installs mdadm from Debian, which takes a minute.' : undefined} onClick={() => act(v, a)}>
                                {busy() === v.device ? 'Working…' : a === 'unmount' ? (v.encrypted && v.unlocked ? 'Unmount & lock' : 'Unmount') : a === 'lock' ? 'Lock' : 'Start array'}
                              </button>}
                        </For>
                      </td>
                    </tr>
                  );
                }}
              </For>
            </tbody>
          </table>
          <Show when={live.error()}><div class="empty">The list of drives is unavailable: {live.error()}</div></Show>
          <Show when={!live.error() && !volumes().length}><div class="empty"><HardDrive size={15} />{live.data() ? 'No drives are attached besides the router’s own. Plug one in and it appears here.' : 'Loading…'}</div></Show>
        </div>
        <div class="table-footer"><span>Every drive plugged into the router, apart from the one it runs from. A drive in a RAID enclosure appears as one drive; two drives in a Linux software RAID array appear as one array. Nothing here formats or changes a drive.</span></div>
      </section>

      <section class="surface">
        <div class="section-title"><h2>Using a drive</h2><span class="tiny-tag">GOOD TO KNOW</span></div>
        <ul class="plain-list">
          <li><b>Mounting makes the drive a folder on the router.</b> To reach it from other machines, point a file share or a media folder at that folder on the <button class="text-button" onClick={() => setPage('File sharing')}>File sharing</button> page.</li>
          <li><b>The folder is remembered, the passphrase is not.</b> Next time the drive is offered the same folder. An encrypted drive asks for its passphrase every time; the router hands it to the drive’s encryption and keeps no copy.</li>
          <li><b>Drives are not mounted again by themselves.</b> After the router restarts, or after a drive has been unplugged, it stays unmounted until you mount it here, and every page of the console says so. Until then its folder is empty, and file shares pointed into it have nothing to serve.</li>
          <li><b>Unmount before unplugging.</b> Unmounting finishes what is being written and locks an encrypted drive again. If file sharing or the media server has files open on it, they are stopped for the moment of the unmount and started again. It is refused while anything else on the router has files open on it.</li>
          <li><b>What serves a drive starts afresh with it.</b> Mounting a drive restarts file sharing or the media server if they serve folders on it, so that they see the drive and not the empty folder that was there before. The same can be done by hand, here or under Services on the System page.</li>
          <li><b>Nothing on a drive can run on the router.</b> Drives are mounted so that programs on them cannot be started here. Drives formatted as FAT, exFAT or NTFS keep no permissions of their own, so who may read and write is decided by the file share.</li>
        </ul>
      </section>

      <Show when={mounting()}>
        {state => (
          <Modal title={`${needsPassphrase(state().volume) ? 'Unlock and mount' : 'Mount'} ${state().volume.name}`} onClose={() => !state().busy && setMounting(null)}
            intro={`${[bytes(state().volume.size), raidName(state().volume.raid), hardware(state().volume.disks)].filter(Boolean).join(' · ')}`}>
            <form onSubmit={mount}>
              <Show when={needsPassphrase(state().volume)}>
                <label class="field">Passphrase
                  <input type="password" autocomplete="off" autofocus value={state().passphrase} onInput={e => patch({ passphrase: e.currentTarget.value, error: '' })} />
                  <small>Used once to unlock the drive ({state().volume.encryption}). The router keeps no copy.</small>
                </label>
              </Show>
              <label class="field">Mount at
                <input spellcheck={false} value={state().destination} placeholder="/mnt/archive" onInput={e => patch({ destination: e.currentTarget.value, error: '' })} />
                <small>{state().remembered ? 'Where this drive went last time. ' : ''}A folder on the router under /mnt, /media or /srv. It is created if it is not there, and remembered for this drive.</small>
              </label>
              <label class="inspector-check"><input type="checkbox" checked={state().readOnly} disabled={state().volume.readOnly} onChange={e => patch({ readOnly: e.currentTarget.checked })} />Read-only: nothing on the drive can be changed</label>
              <Show when={state().error}><p class="connection-error" role="alert">{state().error}</p></Show>
              <div class="modal-actions">
                <button type="button" class="button" disabled={state().busy} onClick={() => setMounting(null)}>Cancel</button>
                <button type="submit" class="button primary" disabled={state().busy}>{state().busy ? (needsPassphrase(state().volume) ? 'Unlocking…' : 'Mounting…') : needsPassphrase(state().volume) ? 'Unlock & mount' : 'Mount'}</button>
              </div>
            </form>
          </Modal>
        )}
      </Show>
    </>
  );
}
