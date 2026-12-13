// The one path by which a draft reaches the router: review → (preview) → apply →
// keep or roll back. The router restores the previous configuration by itself
// unless the administrator confirms in time, so a mistake cannot lock them out.
import { createSignal, createMemo, For, onCleanup, onMount, Show } from 'solid-js';
import { Check, FileText, RotateCcw, ShieldAlert, TriangleAlert } from 'lucide-solid';
import { api, ApiError, type Issue, type RenderedFile } from './api';
import { applied, canApply, cfg, confirming, discard, loadConfig, message, meta, pending, reviewOpen, setApplied, setConfirming, setDraft, setMeta, setReviewOpen, toast } from './store';
import { Modal } from './ui';

const CONFIRM_SECONDS = 90;

export function ApplyBar() {
  return (
    <Show when={canApply() && !confirming() && !reviewOpen()}>
      <div class="apply-bar" role="status">
        <span class="pending-dot" />
        <div>
          <strong>{pending() ? 'Unapplied changes' : 'Configuration not yet applied'}</strong>
          <small>{pending() ? 'Your edits are a draft in this browser tab. The router keeps running its current configuration until you apply.' : 'This router has a saved configuration that has never been activated.'}</small>
        </div>
        <Show when={pending()}><button class="button" onClick={discard}>Discard</button></Show>
        <button class="button primary" onClick={() => setReviewOpen(true)}><Check size={14} />Review &amp; apply</button>
      </div>
    </Show>
  );
}

function IssueList(props: { issues: Issue[] }) {
  return (
    <ul class="issue-list">
      <For each={props.issues}>
        {issue => (
          <li classList={{ error: issue.severity === 'error' }}>
            {issue.severity === 'error' ? <ShieldAlert size={14} /> : <TriangleAlert size={14} />}
            <div><code>{issue.path || 'configuration'}</code><span>{issue.message}</span></div>
          </li>
        )}
      </For>
    </ul>
  );
}

export function ReviewDialog() {
  const [issues, setIssues] = createSignal<Issue[] | null>(null);
  const [error, setError] = createSignal('');
  const [busy, setBusy] = createSignal('');
  const [files, setFiles] = createSignal<RenderedFile[] | null>(null);
  const [file, setFile] = createSignal('');
  const errors = createMemo(() => (issues() || []).filter(i => i.severity === 'error'));
  const warnings = createMemo(() => (issues() || []).filter(i => i.severity !== 'error'));
  const shown = () => files()?.find(f => f.path === file());
  const summary = createMemo(() => {
    const before = applied(), after = cfg();
    if (!before) return [];
    return (Object.keys(after) as Array<keyof typeof after>).filter(key => JSON.stringify(after[key]) !== JSON.stringify(before[key])).map(String);
  });

  async function validate() {
    setError(''); setBusy('validate');
    try { setIssues((await api.validate(cfg())).issues); } catch (e) { setError(message(e)); } finally { setBusy(''); }
  }
  async function preview() {
    setError(''); setBusy('preview');
    try {
      const result = await api.preview(cfg());
      setIssues(result.issues); setFiles(result.files); setFile(result.files[0]?.path || '');
    } catch (e) { setError(message(e)); } finally { setBusy(''); }
  }
  async function apply() {
    setError(''); setBusy('apply');
    const attempted = cfg();
    try {
      const result = await api.apply(attempted, CONFIRM_SECONDS);
      setApplied(structuredClone(attempted));
      setMeta({ generation: result.generation, applied: true });
      setConfirming({ deadline: Date.now() + (result.confirmSeconds || CONFIRM_SECONDS) * 1000 });
      setReviewOpen(false);
    } catch (e) {
      if (e instanceof ApiError && e.issues) setIssues(e.issues);
      setError(e instanceof ApiError && e.status === 422 ? 'The router rejected this configuration. Fix the errors below and try again.' : message(e));
    } finally { setBusy(''); }
  }
  onMount(validate);

  return (
    <Modal title="Review & apply" wide onClose={() => !busy() && setReviewOpen(false)}
      intro="The router checks your draft, installs it, and then waits for you to confirm. If you cannot reach this console afterwards, it restores the previous configuration by itself.">
      <Show when={summary().length}><div class="change-summary">Changed sections: <For each={summary()}>{s => <span class="zone-chip">{s}</span>}</For></div></Show>
      <Show when={busy() === 'validate'}><p class="muted-note">Checking your draft…</p></Show>
      <Show when={issues() && !errors().length && !warnings().length}><div class="connection-feedback">The router found no problems with this configuration.</div></Show>
      <Show when={errors().length}><div class="connection-error" role="alert">{errors().length} error{errors().length > 1 ? 's' : ''} must be fixed before this can be applied.</div><IssueList issues={errors()} /></Show>
      <Show when={warnings().length}><div class="connection-warning">{warnings().length} warning{warnings().length > 1 ? 's' : ''} — you can apply, but read {warnings().length > 1 ? 'them' : 'it'} first.</div><IssueList issues={warnings()} /></Show>
      <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
      <Show when={files()}>
        <div class="preview-files">
          <label class="field">Generated file<select value={file()} onChange={e => setFile(e.currentTarget.value)}><For each={files()!}>{f => <option value={f.path}>{f.path}</option>}</For></select></label>
          <pre class="code-block" tabindex="0">{shown()?.content || 'No files would be written.'}</pre>
        </div>
      </Show>
      <div class="modal-actions">
        <button class="button" style={{ 'margin-right': 'auto' }} disabled={!!busy()} onClick={preview}><FileText size={14} />{busy() === 'preview' ? 'Rendering…' : files() ? 'Refresh preview' : 'Preview generated config'}</button>
        <button class="button" disabled={!!busy()} onClick={() => setReviewOpen(false)}>Keep editing</button>
        <button class="button primary" disabled={!!busy() || !issues() || errors().length > 0} onClick={apply}><Check size={14} />{busy() === 'apply' ? 'Applying…' : 'Apply to router'}</button>
      </div>
    </Modal>
  );
}

export function ConfirmDialog() {
  const [now, setNow] = createSignal(Date.now());
  const [busy, setBusy] = createSignal('');
  const [error, setError] = createSignal('');
  const [expired, setExpired] = createSignal(false);
  // Once the deadline passes the router has already rolled back on its own.
  const tick = () => { setNow(Date.now()); if (Date.now() >= (confirming()?.deadline || 0)) setExpired(true); };
  tick();
  const timer = setInterval(tick, 250);
  onCleanup(() => clearInterval(timer));
  const left = () => Math.max(0, Math.ceil(((confirming()?.deadline || 0) - now()) / 1000));
  const timedOut = expired;

  /** Show what the router is running now, but keep the attempted configuration as the draft so it can be fixed. */
  async function reloadAfterRollback(text: string) {
    const attempted = cfg();
    try {
      await loadConfig();
      setDraft(attempted);
      // The router may still be counting down if this browser's clock ran ahead of it.
      if (confirming()) { setExpired(false); return; }
      toast(text);
    } catch (e) { setError(`${message(e)} Reload this page once the router is reachable again.`); }
  }
  async function keep() {
    setBusy('keep'); setError('');
    try {
      await api.confirm();
      setConfirming(null);
      toast('Changes kept. The router is running the new configuration.');
      try { await loadConfig(); } catch { /* the applied copy already matches the draft */ }
    } catch (e) {
      setError(`${message(e)} If you cannot reach the router it will restore the previous configuration when the countdown ends.`);
    } finally { setBusy(''); }
  }
  async function rollback() {
    setBusy('rollback'); setError('');
    try { await api.rollback(); await reloadAfterRollback('Rolled back. The router is running the previous configuration; your edits are still here as a draft.'); }
    catch (e) { setError(message(e)); } finally { setBusy(''); }
  }

  return (
    <Modal title={timedOut() ? 'Changes were not confirmed' : 'Keep these changes?'}>
      <Show when={!timedOut()} fallback={
        <>
          <p>The countdown ended without a confirmation, so the router restored its previous configuration. Your edits are kept as a draft so you can adjust them and try again.</p>
          <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
          <div class="modal-actions"><button class="button primary" disabled={!!busy()} onClick={async () => { setBusy('reload'); await reloadAfterRollback('Showing the configuration the router is running.'); setBusy(''); }}><RotateCcw size={14} />Reload router state</button></div>
        </>
      }>
        <p>The new configuration is live. Confirm that you can still reach the router; otherwise it returns to the previous configuration automatically.</p>
        <div class="countdown" role="timer" aria-live="off"><strong>{left()}</strong><span>seconds until automatic rollback</span></div>
        <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
        <div class="modal-actions">
          <button class="button" disabled={!!busy()} onClick={rollback}><RotateCcw size={14} />{busy() === 'rollback' ? 'Rolling back…' : 'Roll back now'}</button>
          <button class="button primary" disabled={!!busy()} onClick={keep}><Check size={14} />{busy() === 'keep' ? 'Confirming…' : 'Keep changes'}</button>
        </div>
      </Show>
    </Modal>
  );
}

/** Generation and activation state in a few words, for the sidebar and the System page. */
export function applyState() {
  const m = meta();
  if (confirming()) return 'Waiting for confirmation';
  if (!m.applied) return 'Not yet applied';
  return m.generation === null ? 'No saved configuration' : `Generation ${m.generation} · active`;
}
