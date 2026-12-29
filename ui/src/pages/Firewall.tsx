import { createMemo, createSignal, For, Show } from 'solid-js';
import { Check, FileText, MoveDown, MoveUp, Search, Shield, X } from 'lucide-solid';
import TopologyStudio from '../TopologyStudio';
import { api } from '../api';
import { shadowed, type Rule } from '../policy';
import { cfg, discard, message, pending, selectedZone, setReviewOpen, setSelectedZone, update, zones } from '../store';
import { setSimResult } from '../Simulator';
import { useMap } from '../mapData';
import { bytes, count } from '../format';
import { Modal, Setting, Toggle, useLive } from '../ui';

/** Set from the page heading's "Create rule" button. */
export const [editRequest, setEditRequest] = createSignal<Rule | null>(null);

export function newRule(): Rule {
  const list = zones();
  return { id: crypto.randomUUID(), name: '', source: list.find(z => z.kind !== 'wan')?.name || 'Any', destination: list.find(z => z.kind === 'wan')?.name || 'Any', protocol: 'TCP', port: '443', action: 'Allow', enabled: true, log: false };
}

export default function Firewall() {
  const [search, setSearch] = createSignal(''), [filter, setFilter] = createSignal('All rules');
  const [ruleset, setRuleset] = createSignal<string | null>(null), [rulesetError, setRulesetError] = createSignal('');
  const counters = useLive('counters');
  const map = useMap();
  const rules = () => cfg().rules;
  const setRules = (next: Rule[]) => { update(c => { c.rules = next; }); setSimResult(null); };
  const indexOf = (r: Rule) => rules().findIndex(a => a.id === r.id);
  const shown = createMemo(() => rules().filter(r =>
    (!selectedZone() || r.source === selectedZone() || r.destination === selectedZone() || r.source === 'Any' || r.destination === 'Any') &&
    (filter() === 'All rules' || r.action === filter()) &&
    `${r.name} ${r.source} ${r.destination} ${r.port} ${r.sourceAddress || ''} ${r.destinationAddress || ''}`.toLowerCase().includes(search().toLowerCase())));
  function reorder(id: string, delta: number) {
    const a = [...rules()], i = a.findIndex(r => r.id === id), j = i + delta;
    if (j < 0 || j >= a.length) return;
    [a[i], a[j]] = [a[j], a[i]];
    setRules(a);
  }
  function edit(r: Rule) {
    setEditRequest({ ...r });
    document.querySelector('.topology-studio')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
  async function showRuleset() {
    setRuleset(''); setRulesetError('');
    try { setRuleset((await api.ruleset()).text || 'The router reports no Lignite ruleset. Nothing has been applied yet.'); } catch (e) { setRulesetError(message(e)); }
  }
  const counter = (id: string) => counters.data()?.rules?.[id];

  return (
    <>
      <TopologyStudio zones={zones()} hosts={cfg().hosts} nodes={map.nodes()} candidates={map.candidates()} routerName={cfg().system.hostname} rules={rules()} onRules={setRules} onHosts={hosts => update(c => { c.hosts = hosts; })} pending={pending()} onSave={() => setReviewOpen(true)} onDiscard={discard} editRequest={editRequest()} onEditTaken={() => setEditRequest(null)} />
      <section class="surface rule-surface">
        <div class="section-title">
          <div class="rule-title"><h2>Firewall rules</h2><span class="count-badge">{shown().length}</span>
            <Show when={selectedZone()}><span class="zone-chip filter-chip">{selectedZone()}<button aria-label="Clear zone filter" onClick={() => setSelectedZone(null)}><X size={10} /></button></span></Show>
          </div>
          <div class="rule-tools">
            <label class="search"><Search size={15} /><input aria-label="Search rules" placeholder="Search rules…" value={search()} onInput={e => setSearch(e.currentTarget.value)} /></label>
            <select aria-label="Filter by action" value={filter()} onChange={e => setFilter(e.currentTarget.value)}><option>All rules</option><option>Allow</option><option>Block</option></select>
          </div>
        </div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>ORDER</th><th>RULE NAME</th><th>SOURCE</th><th>DESTINATION</th><th>SERVICE</th><th>ACTION</th><th>OBSERVED</th><th>ENABLED</th><th /></tr></thead>
            <tbody>
              <For each={shown()}>
                {r => (
                  <tr classList={{ disabled: !r.enabled }}>
                    <td><div class="order-cell"><span>{String(indexOf(r) + 1).padStart(2, '0')}</span><div>
                      <button aria-label={`Move ${r.name} up`} disabled={rules()[0].id === r.id} onClick={() => reorder(r.id, -1)}><MoveUp size={11} /></button>
                      <button aria-label={`Move ${r.name} down`} disabled={rules().at(-1)?.id === r.id} onClick={() => reorder(r.id, 1)}><MoveDown size={11} /></button>
                    </div></div></td>
                    <td><button class="rule-name" onClick={() => edit(r)}>{r.name}</button>
                      <Show when={shadowed(rules(), indexOf(r))}><small class="shadow-label">Shadowed by {shadowed(rules(), indexOf(r))?.name}</small></Show>
                      <Show when={r.log}><small class="host-address">Logging matches</small></Show></td>
                    <td><span class="zone-chip">{r.source}</span><small class="host-address">{r.sourceAddress}</small></td>
                    <td><span class="zone-chip">{r.destination}</span><small class="host-address">{r.destinationAddress}</small></td>
                    <td><code>{r.protocol}{r.port !== 'Any' ? ` / ${r.port}` : ''}</code><Show when={r.nat}><small class="host-address">DNAT {r.nat?.publicAddress === 'Any' ? 'WAN address' : r.nat?.publicAddress}:{r.nat?.publicPort}</small></Show></td>
                    <td><span class={`action-badge ${r.action.toLowerCase()}`}>{r.action === 'Allow' ? <Check size={12} /> : <X size={12} />} {r.action}</span></td>
                    <td><Show when={counter(r.id)} fallback={<span class="muted-note">—</span>}><code>{count(counter(r.id)!.packets)} pkts</code><small class="host-address">{bytes(counter(r.id)!.bytes)}</small></Show></td>
                    <td><button role="switch" aria-checked={r.enabled} aria-label={`Enable ${r.name}`} class="switch" classList={{ on: r.enabled }} onClick={() => setRules(rules().map(a => (a.id === r.id ? { ...a, enabled: !a.enabled } : a)))}><span /></button></td>
                    <td><button class="text-button" onClick={() => edit(r)}>Edit</button></td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
          <Show when={!shown().length}><div class="empty">{rules().length ? 'No matching rules. ' : 'No rules yet. Everything between networks is blocked. '}<Show when={rules().length}><button class="text-button" onClick={() => { setSearch(''); setSelectedZone(null); setFilter('All rules'); }}>Clear filters</button></Show></div></Show>
        </div>
        <div class="table-footer">
          <span><Shield size={14} /> Unmatched connections are blocked by default. Observed counts come from the running ruleset{counters.error() ? ' (currently unavailable)' : ''}.</span>
          <div><button class="button" disabled={!pending()} onClick={discard}>Discard changes</button><button class="button primary" disabled={!pending()} onClick={() => setReviewOpen(true)}>Review &amp; apply {pending() && <span class="pending-dot" />}</button></div>
        </div>
      </section>
      <section class="surface page-section">
        <div class="section-title"><h2>Firewall options</h2><button class="button" onClick={showRuleset}><FileText size={14} />View live ruleset</button></div>
        <Setting title="Flow offload" note="Established connections take the nftables fast path. Recommended for multi-gigabit links; switched off automatically while inline intrusion prevention is on.">
          <Toggle label="Flow offload" checked={cfg().firewall.flowOffload} onChange={v => update(c => { c.firewall.flowOffload = v; })} />
        </Setting>
        <Setting title="Log default blocks" note="Write packets dropped by the default policy to the kernel log (rate limited).">
          <Toggle label="Log default blocks" checked={cfg().firewall.logDrops} onChange={v => update(c => { c.firewall.logDrops = v; })} />
        </Setting>
      </section>
      <Show when={ruleset() !== null}>
        <Modal title="Live ruleset" wide onClose={() => setRuleset(null)} intro="This is what the kernel is enforcing right now (nft list table inet lignite), not your draft.">
          <Show when={rulesetError()} fallback={<pre class="code-block tall" tabindex="0">{ruleset() || 'Loading…'}</pre>}><p class="connection-error" role="alert">{rulesetError()}</p></Show>
        </Modal>
      </Show>
    </>
  );
}
