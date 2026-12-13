import { createSignal, For, Index, Show } from 'solid-js';
import { Plus } from 'lucide-solid';
import type { Share } from '../api';
import { cfg, update, zones } from '../store';
import { Modal, Toggle, ZoneChecks } from '../ui';

type Editing = { index: number | null; share: Share; users: string };

export default function Sharing() {
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [error, setError] = createSignal('');
  const samba = () => cfg().samba;
  const open = (index: number | null) => {
    const share: Share = index === null ? { name: '', path: '/srv/', comment: '', readOnly: false, guest: false, users: [] } : structuredClone(samba().shares[index]);
    setEditing({ index, share, users: share.users.join(', ') });
    setError('');
  };
  const patch = (p: Partial<Share>) => setEditing({ ...editing()!, share: { ...editing()!.share, ...p } });
  function save(e: SubmitEvent) {
    e.preventDefault();
    const state = editing()!;
    const users = state.users.split(/[\s,]+/).filter(Boolean);
    const share: Share = { ...state.share, name: state.share.name.trim(), path: state.share.path.trim(), comment: state.share.comment.trim(), users };
    if (!/^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$/.test(share.name)) return setError('Name the share with letters, digits, - or _.');
    if (['global', 'homes', 'printers'].includes(share.name.toLowerCase())) return setError('That name is reserved by Samba.');
    if (samba().shares.some((s, i) => i !== state.index && s.name.toLowerCase() === share.name.toLowerCase())) return setError('Another share already has this name.');
    if (!/^\/[A-Za-z0-9/_. -]*$/.test(share.path) || share.path.split('/').includes('..') || share.path.length < 2) return setError('Enter an absolute folder path on the router, such as /srv/media.');
    if (!users.every(u => /^[a-z_@][a-z0-9_@-]{0,31}$/.test(u))) return setError('Account names are lower-case letters, digits, - or _, separated by commas.');
    update(c => { if (state.index === null) c.samba.shares.push(share); else c.samba.shares[state.index] = share; });
    setEditing(null);
  }
  return (
    <>
      <div class="page-grid">
        <section class="surface">
          <div class="section-title"><h2>File server</h2><Toggle label="File sharing" checked={samba().enabled} onChange={v => update(c => { c.samba.enabled = v; })} /></div>
          <p class="section-note">Samba serves folders on the router’s disk over SMB3 to the networks you choose.</p>
          <label class="field">Workgroup<input maxlength={15} value={samba().workgroup} onInput={e => update(c => { c.samba.workgroup = e.currentTarget.value.toUpperCase().replace(/[^A-Z0-9._-]/g, ''); })} /></label>
          <div class="config-info"><div><strong>Accounts are created on the router</strong><p>Passwords never pass through this console. On the router, run <code>lignite smb-user add &lt;name&gt;</code> for each person, then list the account on the shares they may open.</p></div></div>
        </section>
        <section class="surface">
          <div class="section-title"><h2>Reachable from</h2><span class="tiny-tag">TCP 445</span></div>
          <p class="section-note">The file server only listens on, and is only allowed from, these networks.</p>
          <ZoneChecks zones={zones().filter(z => z.kind !== 'wan')} value={samba().networks} onChange={v => update(c => { c.samba.networks = v; })} />
          <Show when={samba().enabled && !samba().networks.length}><div class="connection-warning">File sharing is on but no network can reach it.</div></Show>
        </section>
      </div>
      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Shares</h2><span class="count-badge">{samba().shares.length}</span></div><button class="button primary" onClick={() => open(null)}><Plus size={14} />Add share</button></div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>NAME</th><th>FOLDER</th><th>ACCESS</th><th>WHO</th><th /></tr></thead>
            <tbody>
              <Index each={samba().shares}>
                {(s, i) => (
                  <tr>
                    <td><button class="rule-name" onClick={() => open(i)}>{s().name}</button><small class="host-address">{s().comment}</small></td>
                    <td><code>{s().path}</code></td>
                    <td><span class="zone-chip">{s().readOnly ? 'Read only' : 'Read & write'}</span></td>
                    <td>{s().guest ? 'Anyone, no password' : s().users.length ? <For each={s().users}>{u => <span class="zone-chip spaced">{u}</span>}</For> : 'Any account'}</td>
                    <td><button class="text-button" onClick={() => open(i)}>Edit</button></td>
                  </tr>
                )}
              </Index>
            </tbody>
          </table>
          <Show when={!samba().shares.length}><div class="empty">No shares yet.</div></Show>
        </div>
      </section>
      <Show when={editing()}>
        {state => (
          <Modal title={state().index === null ? 'Add share' : `Edit ${samba().shares[state().index!]?.name}`} onClose={() => setEditing(null)} intro="The folder must already exist on the router and be readable by the accounts you list.">
            <form onSubmit={save}>
              <div class="form-grid">
                <label>Share name<input required maxlength={64} placeholder="media" value={state().share.name} onInput={e => patch({ name: e.currentTarget.value })} /></label>
                <label>Folder on the router<input required placeholder="/srv/media" value={state().share.path} onInput={e => patch({ path: e.currentTarget.value })} /></label>
              </div>
              <label>Description (optional)<input maxlength={80} value={state().share.comment} onInput={e => patch({ comment: e.currentTarget.value })} /></label>
              <label>Accounts allowed (comma separated, empty = any account)<input disabled={state().share.guest} placeholder="alice, bob" value={state().users} onInput={e => setEditing({ ...state(), users: e.currentTarget.value })} /></label>
              <label class="inspector-check"><input type="checkbox" checked={state().share.readOnly} onChange={e => patch({ readOnly: e.currentTarget.checked })} />Read only</label>
              <label class="inspector-check"><input type="checkbox" checked={state().share.guest} onChange={e => patch({ guest: e.currentTarget.checked })} />Allow access without a password</label>
              <Show when={state().share.guest && !state().share.readOnly}><div class="connection-warning">Anyone on the allowed networks will be able to change or delete files in this folder.</div></Show>
              <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
              <div class="modal-actions">
                <Show when={state().index !== null}><button type="button" class="button danger" onClick={() => { update(c => { c.samba.shares.splice(state().index!, 1); }); setEditing(null); }}>Remove share</button></Show>
                <button type="button" class="button" onClick={() => setEditing(null)}>Cancel</button>
                <button type="submit" class="button primary">{state().index === null ? 'Add to draft' : 'Update draft'}</button>
              </div>
            </form>
          </Modal>
        )}
      </Show>
    </>
  );
}
