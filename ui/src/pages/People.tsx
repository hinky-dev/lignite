// The People plugin's page: the accounts that sign in to the file shares. People are made, given a
// new password and removed at once, on the router: they are not part of the draft, because a
// password is not something a configuration should hold.
import { createSignal, For, Show } from 'solid-js';
import { KeyRound, Palette, Shuffle, Trash2, UserRoundPlus } from 'lucide-solid';
import { api } from '../api';
import { applied, cfg, message, setPage, toast } from '../store';
import { Modal, useLive } from '../ui';
import Face from '../Face';
import { another, LOOKS, lookText, nameProblem, parseLook, passwordProblem, sharesLine, sharesOf, stateWords, type PeopleStatus, type Person } from '../people';

type Dialog =
  | { kind: 'add'; name: string; password: string; again: string; look: string; error: string }
  | { kind: 'password'; person: Person; password: string; again: string; error: string }
  | { kind: 'look'; person: Person; look: string; error: string }
  | { kind: 'remove'; person: Person; error: string };

/** The styles to choose from, each shown as this person would look in it. */
function LookChoice(props: { name: string; look: string; onChange: (look: string) => void }) {
  const current = () => parseLook(props.look, props.name);
  return (
    <div class="look-choice">
      <div class="look-grid" role="radiogroup" aria-label="Picture">
        <For each={LOOKS}>{l => (
          <button type="button" role="radio" aria-checked={current().style === l.id} title={l.name} onClick={() => props.onChange(lookText(l.id, current().style === l.id ? current().variant : 0))}>
            <Face name={props.name || 'someone'} look={current().style === l.id ? props.look : l.id} size={44} />
            <span>{l.name}</span>
          </button>
        )}</For>
      </div>
      <button type="button" class="text-button" onClick={() => props.onChange(another(props.look, props.name))}><Shuffle size={12} /> Another one like it</button>
    </div>
  );
}

/** The two password fields. A component, so that typing in one does not draw them again. */
function PasswordFields(props: { label: string; password: string; again: string; min: number; onChange: (p: { password?: string; again?: string }) => void }) {
  return (
    <div class="form-grid plain">
      <label class="field">{props.label}<input type="password" required autocomplete="new-password" value={props.password} onInput={e => props.onChange({ password: e.currentTarget.value })} /><small>At least {props.min} characters.</small></label>
      <label class="field">Once more<input type="password" required autocomplete="new-password" value={props.again} onInput={e => props.onChange({ again: e.currentTarget.value })} /></label>
    </div>
  );
}

export default function People() {
  const all = useLive('pluginStatus');
  const running = () => !!applied()?.plugins.people?.enabled;
  const status = (): PeopleStatus | null => { const s = all.data()?.people; return s && !s.error ? (s as PeopleStatus) : null; };
  const problem = () => all.error() || all.data()?.people?.error || '';
  const people = () => status()?.people || [];
  const limits = () => status()?.limits || { passwordMin: 8, passwordMax: 127 };
  const [dialog, setDialog] = createSignal<Dialog | null>(null);
  const [busy, setBusy] = createSignal(false);
  const patch = (p: Partial<Dialog>) => setDialog({ ...dialog()!, ...p, error: (p as { error?: string }).error ?? '' } as Dialog);
  const shares = () => cfg().samba.shares;
  const naming = (name: string) => sharesOf(name, shares()).named;

  async function send(action: string, args: Record<string, string>, done: string) {
    setBusy(true);
    try {
      await api.pluginAction('people', action, args);
      setDialog(null);
      toast(done);
      await all.refresh();
    } catch (e) {
      patch({ error: message(e) });
    } finally {
      setBusy(false);
    }
  }

  function submit(e: SubmitEvent) {
    e.preventDefault();
    const d = dialog()!;
    if (d.kind === 'add') {
      const name = d.name.trim();
      const wrong = nameProblem(name, people().map(p => p.name)) || passwordProblem(d.password, d.again, limits());
      if (wrong) return patch({ error: wrong });
      void send('add', { name, password: d.password, look: d.look }, `${name} can sign in now.`);
    } else if (d.kind === 'password') {
      const wrong = passwordProblem(d.password, d.again, limits());
      if (wrong) return patch({ error: wrong });
      void send('password', { name: d.person.name, password: d.password }, `The password of ${d.person.name} is changed.`);
    } else if (d.kind === 'look') {
      void send('look', { name: d.person.name, look: d.look }, `${d.person.name} has a new picture.`);
    } else {
      void send('remove', { name: d.person.name }, `${d.person.name} can no longer sign in.`);
    }
  }

  return (
    <>
      <Show when={status()} fallback={
        <section class="surface"><div class="section-title"><h2>People</h2><span class="tiny-tag">{running() ? 'ON' : 'NOT APPLIED YET'}</span></div>
          <p class="section-note">{!running() ? 'This plugin is switched on in your draft. Review & apply to put it into effect; people can be added then.' : problem() || 'Asking the router…'}</p></section>
      }>
        {s => (
          <section class="surface">
            <div class="section-title">
              <div class="rule-title"><h2>People</h2><span class="count-badge">{s().people.length}</span></div>
              <button class="button primary" disabled={!s().ready} onClick={() => setDialog({ kind: 'add', name: '', password: '', again: '', look: LOOKS[0].id, error: '' })}><UserRoundPlus size={14} />Add a person</button>
            </div>
            <Show when={s().problem}><p class="connection-warning padded-note" role="status">{s().problem}</p></Show>
            <Show when={s().ready && !s().people.length}><p class="section-note">Nobody yet. A share that asks for an account lets nobody in until there is one.</p></Show>
            <div class="people-grid">
              <For each={s().people}>{p => {
                const state = () => stateWords(p.state);
                return (
                  <article class="person-card">
                    <Face name={p.name} look={p.look} size={64} />
                    <div class="person-words">
                      <strong>{p.name}</strong>
                      <small>{sharesLine(p.name, shares(), cfg().samba.enabled)}</small>
                      <Show when={p.state !== 'ok'}><span class="up-badge" classList={{ down: state().tone === 'down', pending: state().tone === 'pending' }}>{state().text}</span></Show>
                    </div>
                    <div class="person-actions">
                      <button class="text-button" onClick={() => setDialog({ kind: 'password', person: p, password: '', again: '', error: '' })}><KeyRound size={12} /> Password</button>
                      <button class="text-button" onClick={() => setDialog({ kind: 'look', person: p, look: lookText(parseLook(p.look, p.name).style, parseLook(p.look, p.name).variant), error: '' })}><Palette size={12} /> Picture</button>
                      <button class="text-button" onClick={() => setDialog({ kind: 'remove', person: p, error: '' })}><Trash2 size={12} /> Remove</button>
                    </div>
                  </article>
                );
              }}</For>
            </div>
            <p class="section-note">Which shares a person may open is set on each share, on the <button class="text-button" onClick={() => setPage('File sharing')}>File sharing</button> page. People are made and removed here at once: they are not part of the configuration, which never holds a password. A password goes to the router over this console’s encrypted connection and straight to Samba, which keeps a scrambled form of it. Lignite keeps it nowhere.</p>
          </section>
        )}
      </Show>

      <Show when={dialog()}>{d => (
        <Modal title={d().kind === 'add' ? 'Add a person' : d().kind === 'password' ? `A new password for ${(d() as { person: Person }).person.name}` : d().kind === 'look' ? `A picture for ${(d() as { person: Person }).person.name}` : `Remove ${(d() as { person: Person }).person.name}?`} onClose={() => !busy() && setDialog(null)}>
          <form class="person-form" onSubmit={submit}>
            <Show when={d().kind === 'add' && (d() as Extract<Dialog, { kind: 'add' }>)}>{a => (
              <>
                <div class="person-preview"><Face name={a().name.trim() || 'someone'} look={a().look} size={72} /><label class="field">Name to sign in with<input required autofocus maxlength={32} autocomplete="off" autocapitalize="none" spellcheck={false} placeholder="ada" value={a().name} onInput={e => patch({ name: e.currentTarget.value.toLowerCase() })} /></label></div>
                <PasswordFields label="Password" password={a().password} again={a().again} min={limits().passwordMin} onChange={patch} />
                <LookChoice name={a().name.trim()} look={a().look} onChange={look => patch({ look })} />
              </>
            )}</Show>
            <Show when={d().kind === 'password' && (d() as Extract<Dialog, { kind: 'password' }>)}>{p => (
              <>
                <PasswordFields label="New password" password={p().password} again={p().again} min={limits().passwordMin} onChange={patch} />
                <p class="section-note">Machines that are signed in with the old password stay signed in until they disconnect.</p>
              </>
            )}</Show>
            <Show when={d().kind === 'look' && (d() as Extract<Dialog, { kind: 'look' }>)}>{l => <LookChoice name={l().person.name} look={l().look} onChange={look => patch({ look })} />}</Show>
            <Show when={d().kind === 'remove' && (d() as Extract<Dialog, { kind: 'remove' }>)}>{r => (
              <>
                <p class="section-note">{r().person.name} will no longer be able to sign in to any share. No files are touched. {r().person.made ? 'The account the router made for them goes too.' : 'Their account on the router was there before and stays; only its access to the shares is taken away.'}</p>
                <Show when={naming(r().person.name).length}><p class="connection-warning">{naming(r().person.name).join(', ')} still {naming(r().person.name).length === 1 ? 'names' : 'name'} {r().person.name}. Take the name off on the File sharing page: a share whose list ends up empty is open to every account.</p></Show>
              </>
            )}</Show>
            <Show when={d().error}><p class="connection-error" role="alert">{d().error}</p></Show>
            <div class="modal-actions">
              <button type="button" class="button" disabled={busy()} onClick={() => setDialog(null)}>Cancel</button>
              <button type="submit" class="button primary" disabled={busy()}>{busy() ? 'Working…' : d().kind === 'add' ? 'Add' : d().kind === 'password' ? 'Change password' : d().kind === 'look' ? 'Use this picture' : 'Remove'}</button>
            </div>
          </form>
        </Modal>
      )}</Show>
    </>
  );
}
