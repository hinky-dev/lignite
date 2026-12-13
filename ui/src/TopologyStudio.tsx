import { createSignal, createEffect, createMemo, For, Show } from 'solid-js';
import { Globe, Monitor, Plus, ArrowRight, Link, RotateCcw, X, Shield, Check, MoveUp, MoveDown } from 'lucide-solid';
import TopologyCanvas from './TopologyCanvas';
import DropRuleModal from './DropRuleModal';
import { dragPointer, endpoint, ruleFromConnection, validIPv4, validPort, validPortSpec, validMac, zoneLayout, type Host, type ZoneInfo, type Position } from './topology';
import { covers, shadowed, type Rule } from './policy';

export default function TopologyStudio(props: {
  zones: ZoneInfo[];
  hosts: Host[];
  rules: Rule[];
  onRules: (rules: Rule[]) => void;
  onHosts: (hosts: Host[]) => void;
  pending: boolean;
  onSave: () => void;
  onDiscard: () => void;
  editRequest: Rule | null;
}) {
  let placeHost: ((kind: string, x: number, y: number) => void) | undefined;
  const [dropDestination, setDropDestination] = createSignal<string | undefined>();
  const [dropSeed, setDropSeed] = createSignal<Host | null>(null);
  const [selected, setSelected] = createSignal<string | null>(null), [connecting, setConnecting] = createSignal(false), [reset, setReset] = createSignal(0),
    [draft, setDraft] = createSignal<Rule | null>(null), [hostDraft, setHostDraft] = createSignal<Host | null>(null), [error, setError] = createSignal(''), [feedback, setFeedback] = createSignal('');
  const hosts = () => props.hosts;
  const layout = createMemo(() => zoneLayout(props.zones.map(z => z.name)));
  const outside = (zone: string) => props.zones.find(z => z.name === zone)?.kind === 'wan';
  const firstOutside = () => props.zones.find(z => z.kind === 'wan')?.name;
  const firstInside = () => props.zones.find(z => z.kind !== 'wan')?.name;
  const known = (id: string) => hosts().some(h => h.id === id) || (id.startsWith('zone:') && id.slice(5) in layout());
  const referenced = (id: string | null) => props.rules.some(r => r.sourceHost === id || r.destinationHost === id);
  const options = () => [...hosts().map(h => ({ id: h.id, name: `${h.name} · ${h.address}` })), ...[...props.zones.map(z => z.name), 'Any'].map(z => ({ id: `zone:${z}`, name: `${z} network` }))];
  const chosen = () => (selected() && known(selected()!) ? endpoint(selected()!, hosts(), layout()) : null);
  const sourceId = (r: Rule) => r.sourceHost || `zone:${r.source}`;
  const destinationId = (r: Rule) => r.destinationHost || `zone:${r.destination}`;
  const existing = createMemo(() => props.rules.some(r => r.id === draft()?.id));
  const preceding = createMemo(() => { const r = draft(); if (!r) return; const i = props.rules.findIndex(a => a.id === r.id); return (i < 0 ? props.rules : props.rules.slice(0, i)).find(a => covers(a, r)); });
  createEffect(() => { const r = props.editRequest; if (r) openRule(r); });
  // A selection can outlive its target when the draft is discarded or a network is removed.
  createEffect(() => { const id = selected(); if (id && !known(id)) { setSelected(null); setConnecting(false); } });

  function openRule(r: Rule) { setDraft(structuredClone(r)); setHostDraft(null); setConnecting(false); setError(''); setFeedback(''); }
  function choose(id: string) {
    if (connecting() && selected() && selected() !== id) { openRule(ruleFromConnection(selected()!, id, hosts(), layout())); setSelected(null); }
    else { setSelected(id); setDraft(null); setHostDraft(null); setError(''); setFeedback(''); }
  }
  function addHost(kind: string, p?: Position, destination?: string) {
    const zone = (kind === 'external' ? firstOutside() : firstInside()) || props.zones[0]?.name;
    if (!zone) { setError('Add a network on the Networks page before creating rules.'); return; }
    setDropDestination(destination);
    setDropSeed({ id: crypto.randomUUID(), name: '', address: '', zone, mac: null, position: p || (kind === 'external' ? [-6, 0.4, 1.5] : [5, 0.4, 2.5]) });
    setDraft(null); setConnecting(false); setError('');
  }
  function updateEndpoint(side: 'source' | 'destination', id: string) {
    const r = draft()!, e = endpoint(id, hosts(), layout());
    setDraft({ ...r, [side]: e.zone, [`${side}Host`]: e.host, [`${side}Address`]: e.address, nat: undefined });
    setFeedback('');
  }
  function update(p: Partial<Rule>) { setDraft({ ...draft()!, ...p }); setError(''); setFeedback(''); }
  const natAllowed = (r: Rule) => outside(r.source) && !outside(r.destination) && r.destination !== 'Any' && !!r.destinationAddress && r.action === 'Allow' && ['TCP', 'UDP'].includes(r.protocol);
  function validate(r: Rule) {
    if (!r.name.trim()) return 'Give this connection a name.';
    if (!validPortSpec(r.port)) return 'Port must be Any, a port from 1–65535, or a range such as 8000-8100.';
    if (r.nat && (!natAllowed(r) || (r.nat.publicAddress !== 'Any' && !validIPv4(r.nat.publicAddress)) || !validPort(r.nat.publicPort) || !validPort(r.port)))
      return 'Port forwarding needs an outside (WAN) source, an internal host, TCP or UDP, Allow, a public address of Any or an IPv4 address, and single numeric public and internal ports.';
    return '';
  }
  function commit() {
    const r = { ...draft()!, name: draft()!.name.trim(), port: draft()!.port.trim() };
    const issue = validate(r);
    if (issue) { setError(issue); return; }
    props.onRules(existing() ? props.rules.map(a => (a.id === r.id ? structuredClone(r) : a)) : [...props.rules, structuredClone(r)]);
    setFeedback('Connection added to your draft. Review & apply to install it on the router.');
    setDraft({ ...r });
  }
  function reorder(delta: number) {
    const r = draft()!;
    const a = [...props.rules], i = a.findIndex(a => a.id === r.id), j = i + delta;
    if (i < 0 || j < 0 || j >= a.length) return;
    [a[i], a[j]] = [a[j], a[i]];
    props.onRules(a);
  }
  function test() {
    const r = draft()!, issue = validate(r);
    if (issue) { setError(issue); return; }
    const policy = existing() ? props.rules.map(a => (a.id === r.id ? r : a)) : [...props.rules, r];
    const found = policy.find(a => covers(a, { ...r, enabled: true }));
    setFeedback(`${found?.action || 'Block'} · ${found ? `first match: ${found.name}` : 'default block'}. Predicted from your draft policy for these endpoints${r.nat ? ' after the proposed translation' : ''}; this is not a live connectivity probe.`);
  }
  function saveHost(h: Host) {
    const mac = (h.mac || '').trim().toLowerCase();
    if (!validIPv4(h.address)) { setError('Enter a single IPv4 address, such as 198.51.100.10.'); return; }
    if (hosts().some(a => a.id !== h.id && a.address === h.address)) { setError('A host with this address already exists.'); return; }
    if (mac && !validMac(mac)) { setError('Enter the MAC address as aa:bb:cc:dd:ee:ff, or leave it empty.'); return; }
    const item: Host = { ...h, name: h.name.trim(), mac: mac || null };
    if (!item.name) { setError('Enter a host name.'); return; }
    props.onHosts(hosts().some(a => a.id === item.id) ? hosts().map(a => (a.id === item.id ? item : a)) : [...hosts(), item]);
    // Rules drawn to this host follow its address and zone; a port forward that no longer fits is dropped.
    props.onRules(props.rules.map(r => {
      if (r.sourceHost !== item.id && r.destinationHost !== item.id) return r;
      const next: Rule = { ...r };
      if (r.sourceHost === item.id) { next.source = item.zone; next.sourceAddress = item.address; }
      if (r.destinationHost === item.id) { next.destination = item.zone; next.destinationAddress = item.address; }
      if (next.nat && !natAllowed(next)) next.nat = undefined;
      return next;
    }));
    setHostDraft(null); setSelected(item.id); setConnecting(false); setError('');
  }

  return (
    <section class="topology-studio">
      <div class="studio-heading">
        <div><span class="eyebrow">TOPOLOGY WORKSPACE</span><h2>Make the connection.</h2><p>Drop to start a rule. Configure its endpoints, then create the connection.</p></div>
        <div class="studio-save">
          <span classList={{ dirty: props.pending }}>{props.pending ? 'Unapplied changes' : 'Matches the router'}</span>
          <button class="button" disabled={!props.pending} onClick={() => { props.onDiscard(); setDraft(null); setFeedback(''); }}>Discard</button>
          <button class="button primary" disabled={!props.pending} onClick={props.onSave}><Check size={14} />Review & apply</button>
        </div>
      </div>
      <div class="studio-tools">
        <span>DROP TO CREATE RULE</span>
        <button draggable onDragStart={e => { e.dataTransfer!.setData('application/lignite-host', 'external'); e.dataTransfer!.effectAllowed = 'copy'; }} onPointerDown={e => dragPointer(e, (x, y) => placeHost?.('external', x, y), () => addHost('external'))} onClick={e => e.detail === 0 && addHost('external')}><Globe size={16} /><div>Inbound rule<small>Drag to canvas · configure after drop</small></div><Plus size={13} /></button>
        <button draggable onDragStart={e => { e.dataTransfer!.setData('application/lignite-host', 'internal'); e.dataTransfer!.effectAllowed = 'copy'; }} onPointerDown={e => dragPointer(e, (x, y) => placeHost?.('internal', x, y), () => addHost('internal'))} onClick={e => e.detail === 0 && addHost('internal')}><Monitor size={16} /><div>Internal rule<small>Drag to canvas · configure after drop</small></div><Plus size={13} /></button>
        <button class="studio-reset" aria-label="Reset topology camera" onClick={() => setReset(v => v + 1)}><RotateCcw size={15} /></button>
      </div>
      <div class="studio-body">
        <div class="studio-map">
          <TopologyCanvas registerDrop={fn => { placeHost = fn; }} zones={props.zones} hosts={hosts()} rules={props.rules} selected={selected()} selectedRule={draft()?.id || null} connecting={connecting()} reset={reset()} onEndpoint={choose} onRule={openRule} onDrop={addHost} onMove={(id, p) => props.onHosts(hosts().map(h => (h.id === id ? { ...h, position: p } : h)))} />
          <div class="map-status" role="status">
            {connecting()
              ? <><Link size={14} /> Source: {chosen()?.name}. Select a destination host or network.<button onClick={() => setConnecting(false)}>Cancel</button></>
              : <><Shield size={14} /> Draft policy · lines are rules, not observed traffic</>}
          </div>
          <div class="connection-list">
            <span>CONNECTIONS</span>
            <For each={props.rules}>
              {(r, i) => (
                <button classList={{ picked: draft()?.id === r.id }} onClick={() => openRule(r)}>
                  <b>{String(i() + 1).padStart(2, '0')}</b>{r.name}
                  <span class={`action-badge ${r.action.toLowerCase()}`}>{r.enabled ? r.action : 'Off'}</span>
                  <Show when={shadowed(props.rules, i())}><span class="collision-mark" title="Shadowed by an earlier rule">!</span></Show>
                </button>
              )}
            </For>
          </div>
        </div>
        <aside class="topology-inspector">
          <Show when={!draft() && !hostDraft() && !selected()}>
            <span class="eyebrow">BUILD VISUALLY</span><h3>Your policy starts here.</h3>
            <div class="studio-steps"><p><b>1</b>Drag a rule from the tray onto the topology.</p><p><b>2</b>Configure source, destination, and service in the dialog.</p><p><b>3</b>Create the rule, then Review & apply to install it.</p></div>
            <div class="config-info"><Globe size={18} /><p>Use port forwarding when publishing a private IPv4 service through your router: an outside source, an internal host, and a public port.</p></div>
            <p class="inspector-note">Select any connection label to edit it. Network regions create zone-wide rules. Drop onto a region to prefill the destination network. Dragging hosts changes only their visual position; dotted tethers show membership outside their region. Every rule is also listed below the canvas.</p>
          </Show>
          <Show when={selected() && !draft() && !hostDraft() && chosen()}>
            <div class="section-title"><span class="eyebrow">SELECTED ENDPOINT</span><button class="icon-button" aria-label="Clear endpoint selection" onClick={() => { setSelected(null); setConnecting(false); }}><X size={16} /></button></div>
            <h3>{chosen()?.name}</h3>
            <code class="endpoint-address">{chosen()?.address || (chosen()?.zone === 'Any' ? 'All addresses in every zone' : 'All addresses in this zone')}</code>
            <p class="inspector-note">{chosen()?.zone === 'Any' ? 'Every network' : outside(chosen()!.zone) ? 'Outside your network' : 'Inside your network'} · {chosen()?.zone}</p>
            <button class="button primary full" onClick={() => setConnecting(true)}><Link size={15} />{connecting() ? 'Choose destination on canvas' : 'Connect to…'}<ArrowRight size={15} /></button>
            <Show when={connecting()}>
              <label class="inspector-label">Or choose destination<select value="" onChange={e => e.currentTarget.value && choose(e.currentTarget.value)}><option value="">Select endpoint…</option><For each={options().filter(o => o.id !== selected())}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
            </Show>
            <Show when={hosts().find(h => h.id === selected())}>
              <button class="button full secondary-host" onClick={() => setHostDraft(structuredClone(hosts().find(h => h.id === selected())!))}>Edit host details</button>
              <button class="text-button remove-host" disabled={referenced(selected())} onClick={() => { props.onHosts(hosts().filter(h => h.id !== selected())); setSelected(null); }}>Remove host</button>
              <p class="inspector-note">{referenced(selected()) ? 'Remove the rules that use this host before deleting it. ' : ''}Drag this host’s marker to reposition it.</p>
            </Show>
          </Show>
          <Show when={hostDraft()}>
            {h => (
              <>
                <div class="section-title"><span class="eyebrow">HOST DETAILS</span><button class="icon-button" aria-label="Cancel host edit" onClick={() => { setHostDraft(null); setError(''); }}><X size={16} /></button></div>
                <h3>{hosts().some(a => a.id === h().id) ? 'Edit host' : 'Place a host'}</h3>
                <form onSubmit={e => { e.preventDefault(); saveHost(h()); }}>
                  <label class="inspector-label">Host name<input required maxlength={48} placeholder="e.g. Remote workstation" value={h().name} onInput={e => setHostDraft({ ...h(), name: e.currentTarget.value })} /></label>
                  <label class="inspector-label">IPv4 address<input required placeholder={outside(h().zone) ? '198.51.100.25' : '192.168.10.50'} value={h().address} onInput={e => setHostDraft({ ...h(), address: e.currentTarget.value })} /></label>
                  <label class="inspector-label">Network zone<select value={h().zone} onChange={e => setHostDraft({ ...h(), zone: e.currentTarget.value })}><For each={props.zones}>{z => <option value={z.name}>{z.kind === 'wan' ? `${z.name} · outside` : z.name}</option>}</For></select></label>
                  <label class="inspector-label">MAC address (optional)<input placeholder="aa:bb:cc:dd:ee:ff" value={h().mac || ''} onInput={e => setHostDraft({ ...h(), mac: e.currentTarget.value })} /></label>
                  <p class="inspector-note">With a MAC address, DHCP always gives this device the address above. Rules that use this host follow its address and zone.</p>
                  <button class="button primary full" type="submit">Save host <Check size={14} /></button>
                </form>
              </>
            )}
          </Show>
          <Show when={draft()}>
            {r => (
              <>
                <div class="section-title"><span class="eyebrow">{existing() ? 'EDIT CONNECTION' : 'NEW CONNECTION'}</span><button class="icon-button" aria-label="Close connection editor" onClick={() => { setDraft(null); setFeedback(''); setError(''); }}><X size={16} /></button></div>
                <h3>Define access.</h3>
                <form onSubmit={e => { e.preventDefault(); commit(); }}>
                  <label class="inspector-label">Connection name<input required maxlength={100} value={r().name} onInput={e => update({ name: e.currentTarget.value })} /></label>
                  <label class="inspector-label">From<select value={sourceId(r())} onChange={e => updateEndpoint('source', e.currentTarget.value)}><For each={options()}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
                  <div class="direction-label"><ArrowRight size={14} /> Direction of initiated traffic</div>
                  <label class="inspector-label">To<select value={destinationId(r())} onChange={e => updateEndpoint('destination', e.currentTarget.value)}><For each={options()}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
                  <div class="form-grid">
                    <label class="inspector-label">Protocol<select value={r().protocol} onChange={e => update({ protocol: e.currentTarget.value as Rule['protocol'], port: ['Any', 'ICMP'].includes(e.currentTarget.value) ? 'Any' : r().port, nat: ['Any', 'ICMP'].includes(e.currentTarget.value) ? undefined : r().nat })}><option>TCP</option><option>UDP</option><option>ICMP</option><option>Any</option></select></label>
                    <label class="inspector-label">Internal port<input required disabled={['Any', 'ICMP'].includes(r().protocol)} value={r().port} placeholder="443, 8000-8100 or Any" onInput={e => update({ port: e.currentTarget.value })} /></label>
                  </div>
                  <label class="inspector-label">Action<select value={r().action} onChange={e => update({ action: e.currentTarget.value as Rule['action'], nat: e.currentTarget.value === 'Block' ? undefined : r().nat })}><option>Allow</option><option>Block</option></select></label>
                  <label class="inspector-check"><input type="checkbox" checked={r().enabled} onChange={e => update({ enabled: e.currentTarget.checked })} />Enable connection</label>
                  <label class="inspector-check"><input type="checkbox" checked={!!r().log} onChange={e => update({ log: e.currentTarget.checked })} />Log matching packets</label>
                  <Show when={natAllowed(r())}>
                    <div class="nat-editor">
                      <label class="inspector-check"><input type="checkbox" checked={!!r().nat} onChange={e => update({ nat: e.currentTarget.checked ? { publicAddress: 'Any', publicPort: validPort(r().port) ? r().port : '443' } : undefined })} />Port forward (DNAT)</label>
                      <Show when={r().nat}>
                        <label class="inspector-label">Router public IPv4<input required value={r().nat!.publicAddress} placeholder="Any" onInput={e => update({ nat: { ...r().nat!, publicAddress: e.currentTarget.value.trim() } })} /></label>
                        <label class="inspector-label">Public port<input required inputmode="numeric" value={r().nat!.publicPort} onInput={e => update({ nat: { ...r().nat!, publicPort: e.currentTarget.value.trim() } })} /></label>
                        <div class="nat-summary"><code>{r().sourceAddress || 'Any outside host'}</code><ArrowRight size={12} /><code>{r().nat!.publicAddress === 'Any' ? 'WAN address' : r().nat!.publicAddress}:{r().nat!.publicPort}</code><ArrowRight size={12} /><code>{r().destinationAddress}:{r().port}</code></div>
                      </Show>
                      <p class="inspector-note">Any means whatever address the WAN interface currently holds, which is the right choice when your provider assigns it by DHCP. Without port forwarding, this rule describes directly routed access.</p>
                    </div>
                  </Show>
                  <Show when={preceding()}><div class="connection-warning">Shadowed by “{preceding()!.name}”. An earlier rule already matches this connection.</div></Show>
                  <div class="inspector-buttons"><button class="button full" type="button" onClick={test}>Preview decision <ArrowRight size={14} /></button><button class="button primary full" type="submit">{existing() ? 'Update draft connection' : 'Add draft connection'}<Check size={14} /></button></div>
                  <Show when={existing()}>
                    <div class="connection-order">
                      <button type="button" class="button" disabled={props.rules[0]?.id === r().id} onClick={() => reorder(-1)}><MoveUp size={13} />Earlier</button>
                      <button type="button" class="button" disabled={props.rules.at(-1)?.id === r().id} onClick={() => reorder(1)}><MoveDown size={13} />Later</button>
                      <button type="button" class="text-button" onClick={() => { props.onRules(props.rules.filter(a => a.id !== r().id)); setDraft(null); setFeedback('Connection removed from your draft.'); }}>Delete</button>
                    </div>
                  </Show>
                </form>
              </>
            )}
          </Show>
          <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
          <Show when={feedback()}><p class="connection-feedback" role="status">{feedback()}</p></Show>
        </aside>
      </div>
      <Show when={dropSeed()}>
        {seed => (
          <DropRuleModal destination={dropDestination()} seed={seed()} hosts={hosts()} zones={props.zones} onCancel={() => setDropSeed(null)}
            onCreate={(h, r) => { if (h) props.onHosts([...hosts(), h]); props.onRules([...props.rules, r]); setDropSeed(null); setSelected(null); openRule(r); setFeedback('Rule created in your draft. Review & apply to install it on the router.'); }} />
        )}
      </Show>
    </section>
  );
}
