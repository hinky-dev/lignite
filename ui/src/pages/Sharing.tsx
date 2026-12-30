import { createSignal, For, Index, Show } from 'solid-js';
import { Cloud, Plus, RefreshCw, X } from 'lucide-solid';
import { api, type S3Backing, type S3ShareStatus, type Share } from '../api';
import { applied, cfg, message, plugins, setPage, pluginPage, toast, update, zones } from '../store';
import Face from '../Face';
import { strangers, toggleUser, type PeopleStatus, type Person } from '../people';
import { folderProblem, folderStatus, kindLabels, serverState, type MediaKind } from '../media';
import { bytes } from '../format';
import { s3Policy } from '../s3';
import { ownerBlocked, ownerNote } from '../shares';
import { Modal, Setting, Toggle, useLive, ZoneChecks } from '../ui';

type Editing = { index: number | null; share: Share; users: string; keyId: string; secret: string; busy: string; keyNote: string; keyError: string };

const newS3 = (): S3Backing => ({ bucket: '', prefix: '', region: 'us-east-1', cacheGb: 10, uploadDelaySecs: 5 });
const validName = (name: string) => /^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$/.test(name);

export default function Sharing() {
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [error, setError] = createSignal('');
  const live = useLive('s3Status');
  const samba = () => cfg().samba;
  const media = () => cfg().media;
  const mediaLive = useLive('mediaStatus');
  const owners = useLive('shareOwners');
  // The people who can sign in, when the People plugin is running: shares then offer them by face.
  const pluginLive = useLive('pluginStatus');
  const peopleOn = () => !!applied()?.plugins.people?.enabled;
  const peopleKnown = (): Person[] | null => { const s = pluginLive.data()?.people as PeopleStatus | undefined; return peopleOn() && s && !s.error && s.ready ? s.people : null; };
  const lookOf = (name: string) => peopleKnown()?.find(p => p.name === name)?.look;
  const hasPeoplePlugin = () => plugins().some(p => p.id === 'people' && !p.problem);
  /** What to say under a share that acts as its folder's owner. */
  const ownerLine = (share: Share) => ownerNote(!!applied()?.samba.enabled && !!applied()?.samba.shares.some(a => a.name === share.name && a.asOwner && a.path === share.path), owners.data()?.owners.find(o => o.share === share.name));
  const [folder, setFolder] = createSignal<{ path: string; kind: MediaKind }>({ path: '', kind: 'all' });
  const [folderError, setFolderError] = createSignal('');
  const [rescanning, setRescanning] = createSignal(false);
  const mediaApplied = () => applied()?.media;
  const mediaState = () => serverState(media().enabled, !!mediaApplied()?.enabled, mediaLive.data());
  const folderState = (path: string) => folderStatus(mediaLive.data()?.folders.find(f => f.path === path)?.state, !!mediaApplied()?.enabled && !!mediaApplied()?.folders.some(f => f.path === path));
  /** Folders of the file shares that are on the router's disk and not served yet: the likely candidates. */
  const suggestions = () => samba().shares.filter(s => !s.s3 && s.path && !folderProblem(s.path, media().folders.map(f => f.path))).map(s => s.path);
  function addFolder() {
    const path = folder().path.trim();
    const problem = folderProblem(path, media().folders.map(f => f.path));
    setFolderError(problem);
    if (problem) return;
    update(c => { c.media.folders.push({ path, kind: folder().kind }); });
    setFolder({ path: '', kind: 'all' });
  }
  async function rescan() {
    setRescanning(true);
    try {
      await api.mediaRescan();
      toast('The media server is going through its folders again. A large library takes a few minutes to reappear on players.');
      await mediaLive.refresh();
    } catch (e) {
      toast(message(e));
    } finally {
      setRescanning(false);
    }
  }
  const liveFor = (name: string): S3ShareStatus | undefined => live.data()?.shares.find(s => s.share === name);
  const open = (index: number | null) => {
    const share: Share = index === null ? { name: '', path: '/srv/', comment: '', readOnly: false, guest: false, users: [] } : structuredClone(samba().shares[index]);
    setEditing({ index, share, users: share.users.join(', '), keyId: '', secret: '', busy: '', keyNote: '', keyError: '' });
    setError('');
  };
  const set = (p: Partial<Editing>) => setEditing({ ...editing()!, ...p });
  const patch = (p: Partial<Share>) => set({ share: { ...editing()!.share, ...p } });
  const patchS3 = (p: Partial<S3Backing>) => patch({ s3: { ...editing()!.share.s3!, ...p } });

  function save(e: SubmitEvent) {
    e.preventDefault();
    const state = editing()!;
    const users = state.users.split(/[\s,]+/).filter(Boolean);
    const share: Share = { ...state.share, name: state.share.name.trim(), path: state.share.path.trim(), comment: state.share.comment.trim(), users };
    if (!validName(share.name)) return setError('Name the share with letters, digits, - or _ (up to 32).');
    if (['global', 'homes', 'printers'].includes(share.name.toLowerCase())) return setError('That name is reserved by Samba.');
    if (samba().shares.some((s, i) => i !== state.index && s.name.toLowerCase() === share.name.toLowerCase())) return setError('Another share already has this name.');
    if (share.s3) {
      const s3 = { ...share.s3, bucket: share.s3.bucket.trim(), prefix: share.s3.prefix.trim().replace(/^\/+|\/+$/g, ''), region: share.s3.region.trim() };
      if (s3.endpoint !== undefined) { s3.endpoint = s3.endpoint.trim(); if (!s3.endpoint) delete s3.endpoint; }
      if (!/^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$/.test(s3.bucket) || s3.bucket.includes('..')) return setError('Bucket names are 3–63 lower-case letters, digits, dots or hyphens.');
      if (s3.prefix && (!/^[A-Za-z0-9/_.-]+$/.test(s3.prefix) || s3.prefix.split('/').some(p => !p || p === '.' || p === '..'))) return setError('The folder is a plain path inside the bucket, such as shared/office.');
      if (!/^[a-z0-9-]{1,32}$/.test(s3.region)) return setError('Enter the bucket’s region, such as us-east-1.');
      if (s3.endpoint && !/^https:\/\/[A-Za-z0-9.:/-]+$/.test(s3.endpoint)) return setError('The endpoint must be an https:// address.');
      share.s3 = s3;
      share.path = '';
    } else if (!/^\/[A-Za-z0-9/_. -]*$/.test(share.path) || share.path.split('/').includes('..') || share.path.length < 2) return setError('Enter an absolute folder path on the router, such as /srv/media.');
    if (!users.every(u => /^[a-z_@][a-z0-9_@-]{0,31}$/.test(u))) return setError('Account names are lower-case letters, digits, - or _, separated by commas.');
    update(c => { if (state.index === null) c.samba.shares.push(share); else c.samba.shares[state.index] = share; });
    setEditing(null);
  }

  /** Keys go straight to the router, apart from the draft, and are never read back. */
  async function keyAction(action: 'save' | 'remove' | 'test') {
    const state = editing()!;
    const name = state.share.name.trim();
    if (!validName(name)) return set({ keyError: 'Give the share its name first; the key is stored under it.', keyNote: '' });
    set({ busy: action, keyError: '', keyNote: '' });
    try {
      if (action === 'save') {
        const result = await api.s3SetCredentials(name, state.keyId.trim(), state.secret.trim());
        set({ busy: '', keyId: '', secret: '', keyNote: result.mounted ? 'Key saved and the bucket reconnected.' : 'Key saved on the router.' });
      } else if (action === 'remove') {
        await api.s3DeleteCredentials(name);
        set({ busy: '', keyNote: 'Key removed from the router.' });
      } else {
        const result = await api.s3Test({ ...state.share, name });
        set({ busy: '', keyNote: result.message });
      }
      await live.refresh();
    } catch (e) {
      set({ busy: '', keyError: message(e) });
    }
  }

  const where = (s: Share) => (s.s3 ? `${s.s3.bucket}${s.s3.prefix ? `/${s.s3.prefix}` : ''}` : s.path);
  const liveText = (s: Share) => {
    const st = liveFor(s.name);
    if (!st) return 'Starts after you apply';
    if (!st.credentials) return 'No access key stored';
    if (!st.mounted) return st.state === 'activating' ? 'Connecting…' : st.state === 'failed' ? 'Could not connect' : 'Not connected';
    return st.waitingUploads ? `Connected · ${st.waitingUploads} waiting to upload` : 'Connected · all uploaded';
  };

  return (
    <>
      <div class="page-grid">
        <section class="surface">
          <div class="section-title"><h2>File server</h2><Toggle label="File sharing" checked={samba().enabled} onChange={v => update(c => { c.samba.enabled = v; })} /></div>
          <p class="section-note">Samba serves folders over SMB3 to the networks you choose. A share’s files live either on the router’s disk or in an S3 bucket.</p>
          <label class="field">Workgroup<input maxlength={15} value={samba().workgroup} onInput={e => update(c => { c.samba.workgroup = e.currentTarget.value.toUpperCase().replace(/[^A-Z0-9._-]/g, ''); })} /></label>
          <Setting title="Show up in network browsers" note="Announces the file server on the chosen networks so it appears in Windows Explorer and macOS Finder without typing an address.">
            <Toggle label="Show up in network browsers" checked={samba().discovery} onChange={v => update(c => { c.samba.discovery = v; })} />
          </Setting>
          <Show when={peopleOn()} fallback={
            <div class="config-info"><div><strong>Accounts are created on the router</strong><p>On the router, run <code>lignite smb-user add &lt;name&gt;</code> for each person, then list the account on the shares they may open.<Show when={hasPeoplePlugin()}> To make accounts here in the console instead, switch on the People plugin on the <button class="text-button" onClick={() => setPage('Plugins')}>Plugins</button> page.</Show></p></div></div>
          }>
            <div class="config-info"><div><strong>{peopleKnown()?.length ?? 0} {peopleKnown()?.length === 1 ? 'person' : 'people'} can sign in</strong><p>Add people and change their passwords on the <button class="text-button" onClick={() => setPage(pluginPage('people'))}>People</button> page, then list them on the shares they may open.</p></div></div>
          </Show>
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
            <thead><tr><th>NAME</th><th>STORED IN</th><th>ACCESS</th><th>WHO</th><th>STATUS</th><th /></tr></thead>
            <tbody>
              <Index each={samba().shares}>
                {(s, i) => (
                  <tr>
                    <td><button class="rule-name" onClick={() => open(i)}>{s().name}</button><small class="host-address">{s().comment}</small></td>
                    <td><Show when={s().s3} fallback={<code>{s().path}</code>}><span class="zone-chip"><Cloud size={11} /> S3</span> <code>{where(s())}</code></Show></td>
                    <td><span class="zone-chip">{s().readOnly ? 'Read only' : 'Read & write'}</span></td>
                    <td>{s().guest ? 'Anyone, no password' : s().users.length ? <><For each={s().users}>{u => <span class="zone-chip spaced" classList={{ 'with-face': !!peopleKnown()?.some(p => p.name === u) }}><Show when={peopleKnown()?.some(p => p.name === u)}><Face name={u} look={lookOf(u)} size={16} /></Show>{u}</span>}</For><Show when={peopleKnown() && !s().guest && strangers(s().users, peopleKnown()!).length}><small class="host-address share-owner amber">{strangers(s().users, peopleKnown()!).join(', ')} {strangers(s().users, peopleKnown()!).length === 1 ? 'is nobody who can sign in' : 'are nobody who can sign in'}</small></Show></> : 'Any account'}<Show when={s().asOwner && !ownerBlocked(s())}><small class="host-address share-owner" classList={{ amber: ownerLine(s()).tone !== 'up' }}>{ownerLine(s()).text}</small></Show></td>
                    <td><Show when={s().s3} fallback={<span class="muted-note">On the router’s disk</span>}>{liveText(s())}<Show when={liveFor(s().name)?.bufferedBytes}><small class="host-address">{bytes(liveFor(s().name)!.bufferedBytes)} buffered on the router</small></Show></Show></td>
                    <td><button class="text-button" onClick={() => open(i)}>Edit</button></td>
                  </tr>
                )}
              </Index>
            </tbody>
          </table>
          <Show when={!samba().shares.length}><div class="empty">No shares yet.</div></Show>
        </div>
        <div class="table-footer"><span>S3 shares keep files on the router only while they are being transferred. A saved file exists only on the router until its upload finishes, usually a few seconds later.</span></div>
      </section>
      <section class="surface rule-surface">
        <div class="section-title">
          <div class="rule-title"><h2>Media server</h2><span class="tiny-tag">DLNA · TCP 8200</span><span class="up-badge" classList={{ down: mediaState().tone === 'down', pending: mediaState().tone === 'pending' }}>{mediaState().text}</span></div>
          <Toggle label="Media server" checked={media().enabled} onChange={v => update(c => { c.media.enabled = v; })} />
        </div>
        <div class="media-settings">
          <p class="section-note">Televisions, consoles and players on the networks you choose find the media server by themselves and play the films, music and pictures in its folders. There are no accounts: anyone on those networks can play everything in them, and nobody can change anything through it.</p>
          <div class="media-fields">
            <label class="field">Name players show<input maxlength={64} value={media().name} onInput={e => update(c => { c.media.name = e.currentTarget.value; })} /></label>
            <div><span class="field-title">Offered on</span><ZoneChecks zones={zones().filter(z => z.kind !== 'wan')} value={media().networks} onChange={v => update(c => { c.media.networks = v; })} /></div>
          </div>
          <Show when={media().enabled && !media().networks.length}><div class="connection-warning">The media server is on but no network can reach it.</div></Show>
        </div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>FOLDER ON THE ROUTER</th><th>LOOK FOR</th><th>STATUS</th><th /></tr></thead>
            <tbody>
              <Index each={media().folders}>
                {(f, i) => (
                  <tr>
                    <td><code>{f().path}</code></td>
                    <td>
                      <select aria-label={`What to look for in ${f().path}`} value={f().kind} onChange={e => update(c => { c.media.folders[i].kind = e.currentTarget.value as MediaKind; })}>
                        <For each={Object.entries(kindLabels)}>{([value, label]) => <option value={value}>{label}</option>}</For>
                      </select>
                    </td>
                    <td><span class="up-badge" classList={{ down: folderState(f().path).tone === 'down', pending: folderState(f().path).tone === 'pending' }}>{folderState(f().path).text}</span></td>
                    <td class="row-actions"><button class="icon-button" aria-label={`Remove ${f().path}`} onClick={() => update(c => { c.media.folders.splice(i, 1); })}><X size={13} /></button></td>
                  </tr>
                )}
              </Index>
            </tbody>
          </table>
          <Show when={!media().folders.length}><div class="empty">No folders yet. Add the folders that hold your films, music and pictures.</div></Show>
        </div>
        <div class="media-settings">
          <div class="inline-add">
            <input aria-label="Folder on the router" list="media-folder-suggestions" placeholder="/srv/media" value={folder().path} onInput={e => { setFolder({ ...folder(), path: e.currentTarget.value }); setFolderError(''); }} onKeyDown={e => { if (e.key === 'Enter') addFolder(); }} />
            <datalist id="media-folder-suggestions"><For each={suggestions()}>{path => <option value={path} />}</For></datalist>
            <select aria-label="What to look for" value={folder().kind} onChange={e => setFolder({ ...folder(), kind: e.currentTarget.value as MediaKind })}>
              <For each={Object.entries(kindLabels)}>{([value, label]) => <option value={value}>{label}</option>}</For>
            </select>
            <button class="button" onClick={addFolder}><Plus size={13} />Add folder</button>
          </div>
          <Show when={folderError()}><p class="connection-error" role="alert">{folderError()}</p></Show>
        </div>
        <div class="table-footer">
          <span>The folder of a file share works well: copy files in over the network and they appear on players a moment later. Folders must be on the router’s disk, and readable by the account the media server runs as, minidlna. Shares kept in S3 cannot be served.</span>
          <button class="button" disabled={rescanning() || !mediaLive.data()?.active} title="Go through every folder again, for files that did not show up by themselves" onClick={rescan}><RefreshCw size={13} />{rescanning() ? 'Restarting…' : 'Rescan folders'}</button>
        </div>
      </section>
      <Show when={editing()}>
        {state => (
          <Modal wide={!!state().share.s3} title={state().index === null ? 'Add share' : `Edit ${samba().shares[state().index!]?.name}`} onClose={() => setEditing(null)} intro={state().share.s3 ? 'Files in this share are stored in the bucket. The router only buffers them on the way.' : 'The folder must already exist on the router and be readable by the accounts you list.'}>
            <form onSubmit={save}>
              <div class="form-grid">
                <label>Share name<input required maxlength={32} placeholder="media" value={state().share.name} onInput={e => patch({ name: e.currentTarget.value })} /></label>
                <label>Stored in
                  <select value={state().share.s3 ? 's3' : 'local'} onChange={e => patch(e.currentTarget.value === 's3' ? { s3: state().share.s3 || newS3(), path: '' } : { s3: undefined, path: state().share.path || '/srv/' })}>
                    <option value="local">A folder on the router</option>
                    <option value="s3">An S3 bucket</option>
                  </select>
                </label>
              </div>
              <Show when={!state().share.s3}>
                <label>Folder on the router<input required placeholder="/srv/media" value={state().share.path} onInput={e => patch({ path: e.currentTarget.value })} /></label>
              </Show>
              <Show when={state().share.s3}>
                {s3 => (
                  <>
                    <div class="form-grid">
                      <label>Bucket<input required placeholder="my-team-files" value={s3().bucket} onInput={e => patchS3({ bucket: e.currentTarget.value.toLowerCase() })} /></label>
                      <label>Folder in the bucket (optional)<input placeholder="shared/office" value={s3().prefix} onInput={e => patchS3({ prefix: e.currentTarget.value })} /></label>
                      <label>Region<input required placeholder="us-east-1" value={s3().region} onInput={e => patchS3({ region: e.currentTarget.value.toLowerCase() })} /></label>
                      <label>Endpoint (only for non-AWS services)<input placeholder="https://s3.example.com" value={s3().endpoint || ''} onInput={e => patchS3({ endpoint: e.currentTarget.value })} /></label>
                      <label>Buffer on the router (GB)<input inputmode="numeric" value={String(s3().cacheGb)} onInput={e => patchS3({ cacheGb: Number(e.currentTarget.value.replace(/\D/g, '').slice(0, 4)) })} /></label>
                      <label>Wait before uploading (seconds)<input inputmode="numeric" value={String(s3().uploadDelaySecs)} onInput={e => patchS3({ uploadDelaySecs: Number(e.currentTarget.value.replace(/\D/g, '').slice(0, 4)) })} /></label>
                    </div>
                    <div class="key-box">
                      <div class="section-title"><strong>Access key</strong><span class="tiny-tag">{liveFor(state().share.name.trim())?.credentials ? `STORED · …${liveFor(state().share.name.trim())!.keyHint}` : 'NOT STORED'}</span></div>
                      <p class="section-note">The key is saved on the router straight away, apart from your draft. It is readable only by the router’s root account, is left out of configuration exports, and is never shown again. Use a key made for this bucket alone, not your account’s main key.</p>
                      <div class="form-grid">
                        <label>Access key ID<input autocomplete="off" spellcheck={false} placeholder="AKIA…" value={state().keyId} onInput={e => set({ keyId: e.currentTarget.value })} /></label>
                        <label>Secret access key<input type="password" autocomplete="new-password" value={state().secret} onInput={e => set({ secret: e.currentTarget.value })} /></label>
                      </div>
                      <div class="button-row">
                        <button type="button" class="button" disabled={!!state().busy || !state().keyId || !state().secret} onClick={() => keyAction('save')}>{state().busy === 'save' ? 'Saving…' : 'Save key on the router'}</button>
                        <button type="button" class="button" disabled={!!state().busy} onClick={() => keyAction('test')}>{state().busy === 'test' ? 'Testing…' : 'Test connection'}</button>
                        <Show when={liveFor(state().share.name.trim())?.credentials}><button type="button" class="text-button" disabled={!!state().busy} onClick={() => keyAction('remove')}>Remove stored key</button></Show>
                      </div>
                      <Show when={state().keyNote}><p class="connection-feedback" role="status">{state().keyNote}</p></Show>
                      <Show when={state().keyError}><p class="connection-error" role="alert">{state().keyError}</p></Show>
                      <details class="policy">
                        <summary>Permissions this key needs</summary>
                        <p class="section-note">In AWS, create an IAM user for this share, attach this policy to it, and create its access key. It allows this bucket{s3().prefix ? ' folder' : ''} and nothing else.</p>
                        <pre>{s3Policy(s3())}</pre>
                        <button type="button" class="text-button" onClick={() => navigator.clipboard.writeText(s3Policy(s3())).then(() => toast('Policy copied.'), () => toast('Could not copy; select the text instead.'))}>Copy policy</button>
                      </details>
                    </div>
                  </>
                )}
              </Show>
              <label>Description (optional)<input maxlength={80} value={state().share.comment} onInput={e => patch({ comment: e.currentTarget.value })} /></label>
              <label>Accounts allowed (comma separated, empty = any account)<input disabled={state().share.guest} placeholder="alice, bob" value={state().users} onInput={e => set({ users: e.currentTarget.value })} /></label>
              <Show when={!state().share.guest && peopleKnown()?.length}>
                <div class="people-picks" role="group" aria-label="People to allow">
                  <For each={peopleKnown()!}>{p => {
                    const on = () => state().users.split(/[\s,]+/).includes(p.name);
                    return <button type="button" aria-pressed={on()} classList={{ on: on() }} onClick={() => set({ users: toggleUser(state().users, p.name) })}><Face name={p.name} look={p.look} size={22} />{p.name}</button>;
                  }}</For>
                </div>
              </Show>
              <label class="inspector-check"><input type="checkbox" checked={state().share.readOnly} onChange={e => patch({ readOnly: e.currentTarget.checked })} />Read only</label>
              <label class="inspector-check"><input type="checkbox" checked={state().share.guest} onChange={e => patch(e.currentTarget.checked ? { guest: true, asOwner: undefined } : { guest: false })} />Allow access without a password</label>
              <Show when={!state().share.s3}>
                <label class="inspector-check"><input type="checkbox" checked={!!state().share.asOwner && !state().share.guest} disabled={state().share.guest} onChange={e => patch({ asOwner: e.currentTarget.checked || undefined })} />Read and write files as the folder’s owner</label>
                <p class="field-note">{state().share.guest
                  ? ownerBlocked(state().share)
                  : 'For a drive from another computer, whose files belong to accounts this router does not have. People still sign in with the accounts above; once in, everyone reads and writes as whoever owns the share’s folder, so all of it is reachable and new files match the rest. Nothing on the drive is changed.'}</p>
              </Show>
              <Show when={state().share.guest && !state().share.readOnly}><div class="connection-warning">Anyone on the allowed networks will be able to change or delete files in this {state().share.s3 ? 'bucket' : 'folder'}.</div></Show>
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
