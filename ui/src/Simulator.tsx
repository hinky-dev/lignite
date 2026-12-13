// "Follow the packet": a first-match prediction against the draft policy.
import { createEffect, createSignal, For, Show } from 'solid-js';
import { ArrowRight, X } from 'lucide-solid';
import { evaluate, type Rule } from './policy';
import { cfg, toast, zones } from './store';
import { Modal } from './ui';
import { validPort } from './topology';

export const [simOpen, setSimOpen] = createSignal(false);
export const [simResult, setSimResult] = createSignal<{ rule?: Rule; source: string; destination: string } | null>(null);

export function Simulator() {
  const names = () => zones().map(z => z.name);
  const [src, setSrc] = createSignal(''), [dst, setDst] = createSignal(''), [protocol, setProtocol] = createSignal<Rule['protocol']>('TCP'), [port, setPort] = createSignal('443'), [error, setError] = createSignal('');
  createEffect(() => {
    const list = zones();
    if (!names().includes(src())) setSrc(list.find(z => z.kind !== 'wan')?.name || list[0]?.name || '');
    if (!names().includes(dst())) setDst(list.find(z => z.kind === 'wan')?.name || list[0]?.name || '');
  });
  function trace(e: SubmitEvent) {
    e.preventDefault();
    if (protocol() !== 'ICMP' && !validPort(port())) { setError('Enter a port from 1 to 65535.'); return; }
    setSimResult({ rule: evaluate(cfg().rules, src(), dst(), protocol(), protocol() === 'ICMP' ? 'Any' : port()), source: src(), destination: dst() });
    setSimOpen(false);
    toast('Predicted path highlighted on the overview.');
  }
  return (
    <Show when={simOpen()}>
      <Modal title="Follow the packet" onClose={() => setSimOpen(false)} intro="Evaluate a zone-to-zone connection against your draft policy. Host-specific rules are left out here; use Preview decision in the topology inspector for those. This is a prediction, not a live probe.">
        <form onSubmit={trace}>
          <div class="form-grid">
            <label>Source<select value={src()} onChange={e => setSrc(e.currentTarget.value)}><For each={names()}>{z => <option>{z}</option>}</For></select></label>
            <label>Destination<select value={dst()} onChange={e => setDst(e.currentTarget.value)}><For each={names()}>{z => <option>{z}</option>}</For></select></label>
            <label>Protocol<select value={protocol()} onChange={e => setProtocol(e.currentTarget.value as Rule['protocol'])}><option>TCP</option><option>UDP</option><option>ICMP</option></select></label>
            <label>Port<input inputmode="numeric" required disabled={protocol() === 'ICMP'} value={protocol() === 'ICMP' ? '' : port()} onInput={e => { setPort(e.currentTarget.value.trim()); setError(''); }} /></label>
          </div>
          <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
          <div class="modal-actions"><button class="button primary" type="submit" disabled={!names().length}>Trace connection <ArrowRight size={16} /></button></div>
        </form>
      </Modal>
    </Show>
  );
}

export function TraceResult() {
  return (
    <Show when={simResult()}>
      {res => (
        <div class="trace-result">
          <div class={`action-badge ${res().rule?.action === 'Allow' ? 'allow' : 'block'}`}>{res().rule?.action || 'Block'}</div>
          <div><strong>{res().source} → {res().destination}</strong><small>{res().rule ? `Matched: ${res().rule!.name}` : 'Default block · no matching rule'} · predicted from draft</small></div>
          <button aria-label="Clear prediction" class="icon-button" onClick={() => setSimResult(null)}><X size={17} /></button>
        </div>
      )}
    </Show>
  );
}
