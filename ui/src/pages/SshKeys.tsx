import { createEffect, createSignal, For, Show } from 'solid-js';
import { KeyRound, Plus } from 'lucide-solid';
import { api } from '../api';
import { cfg, status, toast, update } from '../store';
import { fingerprint, keyName, kindLabel, parsePublicKey } from '../sshkey';
import { Modal, Setting, Toggle, usePoll } from '../ui';

type Adding = { name: string; user: string; text: string; error: string };

/** The "SSH keys" card on the System page: public keys that may log in to the router. */
export default function SshKeys() {
  const accounts = usePoll(api.accounts, 60000);
  const [adding, setAdding] = createSignal<Adding | null>(null);
  /** Fingerprints by stored key, filled in as they are computed. */
  const [prints, setPrints] = createSignal<Record<string, string>>({});
  const keys = () => cfg().system.sshKeys || [];
  const passwords = () => cfg().system.sshPasswordLogin !== false;
  const names = () => accounts.data()?.accounts.map(a => a.name) || [];
  const address = () => (status()?.interfaces.find(i => i.kind === 'lan')?.addresses[0] || '').split('/')[0] || 'router-address';

  createEffect(() => {
    for (const k of keys()) {
      if (prints()[k.key] === undefined) {
        setPrints(p => ({ ...p, [k.key]: '' }));
        fingerprint(k.key).then(f => setPrints(p => ({ ...p, [k.key]: f })), () => setPrints(p => ({ ...p, [k.key]: 'unavailable' })));
      }
    }
  });

  const open = () => setAdding({ name: '', user: names().find(n => n !== 'root') || names()[0] || '', text: '', error: '' });

  function add(e: SubmitEvent) {
    e.preventDefault();
    const state = adding()!;
    const parsed = parsePublicKey(state.text);
    // A private key pasted by mistake is cleared from the dialog at once and goes nowhere.
    if (!parsed.ok) return setAdding({ ...state, text: state.text.includes('PRIVATE KEY') ? '' : state.text, error: parsed.error });
    const user = state.user.trim();
    if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(user)) return setAdding({ ...state, error: 'Choose the account this key logs in to.' });
    if (keys().some(k => k.user === user && k.key === parsed.key)) return setAdding({ ...state, error: `This key is already listed for ${user}.` });
    const name = keyName(state.name, parsed.comment);
    update(c => { c.system.sshKeys = [...(c.system.sshKeys || []), { name, user, key: parsed.key }]; });
    setAdding(null);
    toast(`${name} can log in as ${user} once you apply.`);
  }

  const remove = (index: number) => {
    const name = keys()[index]?.name;
    update(c => { c.system.sshKeys = (c.system.sshKeys || []).filter((_, i) => i !== index); });
    toast(`${name} is removed from your draft. It stops working once you apply.`);
  };

  return (
    <section class="surface span-2 rule-surface">
      <div class="section-title"><div class="rule-title"><h2>SSH keys</h2><span class="count-badge">{keys().length}</span></div><button class="button primary" onClick={open}><Plus size={14} />Add key</button></div>
      <div class="table-scroll">
        <table>
          <thead><tr><th>NAME</th><th>LOGS IN AS</th><th>TYPE</th><th>FINGERPRINT</th><th /></tr></thead>
          <tbody>
            <For each={keys()}>
              {(k, i) => (
                <tr>
                  <td><span class="rule-name">{k.name}</span></td>
                  <td><code>{k.user}</code><Show when={k.user === 'root'}><small class="host-address">full control</small></Show></td>
                  <td>{kindLabel(k.key)}</td>
                  <td><code class="fingerprint">{prints()[k.key] || '…'}</code></td>
                  <td><button class="text-button" onClick={() => remove(i())}>Remove</button></td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
        <Show when={!keys().length}><div class="empty"><KeyRound size={16} /> No keys yet. Add your public key to log in over SSH without typing a password.</div></Show>
      </div>
      <div class="ssh-passwords">
        <Setting title="Password logins over SSH" note={passwords() ? 'An account’s password is accepted as well as its keys. Turn this off once your key works, so a key is the only way in over SSH.' : 'Off: only keys log in over SSH. This console, and a keyboard and screen on the router itself, still take a password, so you can turn this back on here.'}>
          <Toggle label="Password logins over SSH" checked={passwords()} onChange={v => update(c => { c.system.sshPasswordLogin = v; })} />
        </Setting>
        <Show when={!passwords() && !keys().length}><div class="connection-warning">No key is listed here. Unless one is already installed in an account’s own <code>~/.ssh/authorized_keys</code>, nobody will be able to log in over SSH once you apply.</div></Show>
      </div>
      <p class="section-note footer-note">Log in with <code>ssh{cfg().system.sshPort === 22 ? '' : ` -p ${cfg().system.sshPort}`} {keys()[0]?.user || 'account'}@{address()}</code> from a network that allows management access. Keys are kept on the router in a file only root can change; the usual <code>~/.ssh/authorized_keys</code> still works. The fingerprint is what <code>ssh-keygen -lf</code> prints for the same key on your computer.</p>

      <Show when={adding()}>
        {state => (
          <Modal title="Add an SSH key" wide onClose={() => setAdding(null)} intro="Paste the public half of your key. It stays in your draft until you review and apply.">
            <form onSubmit={add}>
              <div class="form-grid">
                <label>Name<input maxlength={60} placeholder="e.g. Work laptop" value={state().name} onInput={e => setAdding({ ...state(), name: e.currentTarget.value })} /></label>
                <label>Logs in as
                  <Show when={names().length} fallback={<input required placeholder="account on the router" value={state().user} onInput={e => setAdding({ ...state(), user: e.currentTarget.value.toLowerCase(), error: '' })} />}>
                    <select value={state().user} onChange={e => setAdding({ ...state(), user: e.currentTarget.value, error: '' })}><For each={names()}>{n => <option value={n}>{n === 'root' ? 'root (full control of the router)' : n}</option>}</For></select>
                  </Show>
                </label>
              </div>
              <label class="field">Public key<textarea required rows={4} spellcheck={false} autocomplete="off" class="key-paste" placeholder="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA… you@laptop" value={state().text} onInput={e => setAdding({ ...state(), text: e.currentTarget.value, error: '' })} /><small>On your computer it is the file ending in <code>.pub</code>, for example <code>cat ~/.ssh/id_ed25519.pub</code>. To make a key pair: <code>ssh-keygen -t ed25519</code>. Never paste the private key, the file without <code>.pub</code>.</small></label>
              <Show when={state().user === 'root'}><div class="connection-warning">This key will log in as root, with full control of the router and nothing to confirm. An ordinary account that uses sudo is safer.</div></Show>
              <Show when={state().error}><p class="connection-error" role="alert">{state().error}</p></Show>
              <div class="modal-actions"><button type="button" class="button" onClick={() => setAdding(null)}>Cancel</button><button type="submit" class="button primary">Add to draft</button></div>
            </form>
          </Modal>
        )}
      </Show>
    </section>
  );
}
