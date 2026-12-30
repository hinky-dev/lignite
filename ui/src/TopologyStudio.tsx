import { createSignal, createEffect, createMemo, For, Show } from 'solid-js';
import { Globe, Monitor, Plus, ArrowRight, Link, RotateCcw, X, Shield, Check, MoveUp, MoveDown } from 'lucide-solid';
import NetworkMap from './NetworkMap';
import DropRuleModal from './DropRuleModal';
import { dragPointer, endpoint, ruleFromConnection, validIPv4, validPort, validPortSpec, validMac, type Host, type ZoneInfo } from './topology';
import { adoptEndpoints, nodeStatus, type MapNode } from './map';
import { covers, shadowed, type Rule } from './policy';
import { addressFamily } from './quickrule';

export default function TopologyStudio(props: {
  zones: ZoneInfo[];
  hosts: Host[];
  /** Every machine on the map, and those among them that are not configured hosts yet, as the hosts they would become. */
  nodes: MapNode[];
  candidates: Host[];
  routerName: string;
  rules: Rule[];
  onRules: (rules: Rule[]) => void;
  onHosts: (hosts: Host[]) => void;
  pending: boolean;
  onSave: () => void;
  onDiscard: () => void;
  editRequest: Rule | null;
  onEditTaken?: () => void;
}) {
  let placeHost: ((kind: string, x: number, y: number) => void) | undefined;
  const [dropDestination, setDropDestination] = createSignal<string | undefined>();
  const [dropSeed, setDropSeed] = createSignal<Host | null>(null);
  const [selected, setSelected] = createSignal<string | null>(null), [connecting, setConnecting] = createSignal(false), [reset, setReset] = createSignal(0),
    [draft, setDraft] = createSignal<Rule | null>(null), [hostDraft, setHostDraft] = createSignal<Host | null>(null), [error, setError] = createSignal(''), [feedback, setFeedback] = createSignal('');
  const hosts = () => props.hosts;
  const zoneNames = () => props.zones.map(z => z.name);
  /** Everything a rule can name: configured hosts, and machines that become hosts once a rule names them. */
  const everyHost = createMemo(() => [...hosts(), ...props.candidates]);
  const outside = (zone: string) => props.zones.find(z => z.name === zone)?.kind === 'wan';
  const firstOutside = () => props.zones.find(z => z.kind === 'wan')?.name;
  const firstInside = () => props.zones.find(z => z.kind !== 'wan')?.name;
  const known = (id: string) => everyHost().some(h => h.id === id) || id === 'zone:Any' || (id.startsWith('zone:') && zoneNames().includes(id.slice(5)));
  const referenced = (id: string | null) => props.rules.some(r => r.sourceHost === id || r.destinationHost === id);
  const options = () => [...everyHost().map(h => ({ id: h.id, name: `${h.name} · ${h.address}` })), ...[...props.zones.map(z => z.name), 'Any'].map(z => ({ id: `zone:${z}`, name: `${z} network` }))];
  const chosen = () => (selected() && known(selected()!) ? endpoint(selected()!, everyHost(), zoneNames()) : null);
  const chosenNode = () => props.nodes.find(n => n.id === selected());
  const sourceId = (r: Rule) => r.sourceHost || `zone:${r.source}`;
  const destinationId = (r: Rule) => r.destinationHost || `zone:${r.destination}`;
  const existing = createMemo(() => props.rules.some(r => r.id === draft()?.id));
  const preceding = createMemo(() => { const r = draft(); if (!r) return; const i = props.rules.findIndex(a => a.id === r.id); return (i < 0 ? props.rules : props.rules.slice(0, i)).find(a => covers(a, r)); });
  createEffect(() => { const r = props.editRequest; if (r) { openRule(r); props.onEditTaken?.(); } });
  // A selection can outlive its target when the draft is discarded or a network is removed.
  createEffect(() => { const id = selected(); if (id && !known(id)) { setSelected(null); setConnecting(false); } });

  function openRule(r: Rule) { setDraft(structuredClone(r)); setHostDraft(null); setConnecting(false); setError(''); setFeedback(''); }
  function choose(id: string) {
    if (!known(id)) { setError('The router does not know an address for this device, so a rule cannot name it.'); return; }
    if (connecting() && selected() && selected() !== id) { openRule(ruleFromConnection(selected()!, id, everyHost(), zoneNames())); setSelected(null); }
    else { setSelected(id); setDraft(null); setHostDraft(null); setError(''); setFeedback(''); }
  }
  function startRule(kind: string, destination?: string) {
    const zone = (kind === 'external' ? firstOutside() : firstInside()) || props.zones[0]?.name;
    if (!zone) { setError('Add a network on the Networks page before creating rules.'); return; }
    setDropDestination(destination && known(destination) ? destination : undefined);
    setDropSeed({ id: crypto.randomUUID(), name: '', address: '', zone, mac: null, position: [0, 0, 0] });
    setDraft(null); setConnecting(false); setError('');
  }
  function updateEndpoint(side: 'source' | 'destination', id: string) {
    const r = draft()!, e = endpoint(id, everyHost(), zoneNames());
    setDraft({ ...r, [side]: e.zone, [`${side}Host`]: e.host, [`${side}Address`]: e.address, nat: undefined });
    setFeedback('');
  }
  function update(p: Partial<Rule>) { setDraft({ ...draft()!, ...p }); setError(''); setFeedback(''); }
  /** An address typed for a side that is a whole network narrows the rule to it. Emptied, the rule is about the whole network again. */
  function narrow(side: 'source' | 'destination', value: string) {
    const next = { ...draft()! };
    if (value.trim()) next[`${side}Address`] = value.trim(); else delete next[`${side}Address`];
    if (side === 'destination' && !value.trim()) next.nat = undefined;
    setDraft(next); setError(''); setFeedback('');
  }
  const natAllowed = (r: Rule) => outside(r.source) && !outside(r.destination) && r.destination !== 'Any' && !!r.destinationAddress && r.action === 'Allow' && ['TCP', 'UDP'].includes(r.protocol);
  function validate(r: Rule) {
    if (!r.name.trim()) return 'Give this connection a name.';
    if (!validPortSpec(r.port)) return 'Port must be Any, a port from 1–65535, or a range such as 8000-8100.';
    for (const a of [r.sourceAddress, r.destinationAddress]) if (a && !addressFamily(a)) return `${a} is not an address. Use an IPv4 or IPv6 address, or a network such as 203.0.113.0/24.`;
    if (r.sourceAddress && r.destinationAddress && addressFamily(r.sourceAddress) !== addressFamily(r.destinationAddress)) return 'One address is IPv4 and the other IPv6, and no connection has one of each.';
    if (r.nat && (!natAllowed(r) || (r.nat.publicAddress !== 'Any' && !validIPv4(r.nat.publicAddress)) || !validPort(r.nat.publicPort) || !validPort(r.port)))
      return 'Port forwarding needs an outside (WAN) source, an internal host, TCP or UDP, Allow, a public address of Any or an IPv4 address, and single numeric public and internal ports.';
    return '';
  }
  function commit() {
    const typed = { ...draft()!, name: draft()!.name.trim(), port: draft()!.port.trim() };
    const issue = validate(typed);
    if (issue) { setError(issue); return; }
    const r = adopt(typed);
    props.onRules(existing() ? props.rules.map(a => (a.id === r.id ? structuredClone(r) : a)) : [...props.rules, structuredClone(r)]);
    setFeedback('Connection added to your draft. Review & apply to install it on the router.');
    setDraft({ ...r });
  }
  /** A machine the rule names that is not a configured host yet becomes one, so the rule has something lasting to point at. */
  function adopt(rule: Rule): Rule {
    const result = adoptEndpoints(rule, hosts(), props.candidates, () => crypto.randomUUID());
    if (result.added.length) props.onHosts([...hosts(), ...result.added]);
    return result.rule;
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
        <div><span class="eyebrow">NETWORK MAP</span><h2>Make the connection.</h2><p>Select a device or a network and connect it to another, or drop a rule onto the map.</p></div>
        <div class="studio-save">
          <span classList={{ dirty: props.pending }}>{props.pending ? 'Unapplied changes' : 'Matches the router'}</span>
          <button class="button" disabled={!props.pending} onClick={() => { props.onDiscard(); setDraft(null); setFeedback(''); }}>Discard</button>
          <button class="button primary" disabled={!props.pending} onClick={props.onSave}><Check size={14} />Review & apply</button>
        </div>
      </div>
      <div class="studio-tools">
        <span>DROP TO CREATE RULE</span>
        <button draggable onDragStart={e => { e.dataTransfer!.setData('application/lignite-host', 'external'); e.dataTransfer!.effectAllowed = 'copy'; }} onPointerDown={e => dragPointer(e, (x, y) => placeHost?.('external', x, y), () => startRule('external'))} onClick={e => e.detail === 0 && startRule('external')}><Globe size={16} /><div>Inbound rule<small>Drag onto the map · configure after drop</small></div><Plus size={13} /></button>
        <button draggable onDragStart={e => { e.dataTransfer!.setData('application/lignite-host', 'internal'); e.dataTransfer!.effectAllowed = 'copy'; }} onPointerDown={e => dragPointer(e, (x, y) => placeHost?.('internal', x, y), () => startRule('internal'))} onClick={e => e.detail === 0 && startRule('internal')}><Monitor size={16} /><div>Internal rule<small>Drag onto the map · configure after drop</small></div><Plus size={13} /></button>
        <button class="studio-reset" aria-label="Reset map view" onClick={() => setReset(v => v + 1)}><RotateCcw size={15} /></button>
      </div>
      <div class="studio-body">
        <div class="studio-map">
          <NetworkMap registerDrop={fn => { placeHost = fn; }} zones={props.zones} nodes={props.nodes} rules={props.rules} routerName={props.routerName} selected={selected()} selectedRule={draft()?.id || null} connecting={connecting()} reset={reset()} offerAny caption="DRAFT RULES · LIVE DEVICES" onEndpoint={choose} onRule={openRule} onDrop={startRule} />
          <div class="map-status" role="status">
            {connecting()
              ? <><Link size={14} /> Source: {chosen()?.name}. Select a destination host or network.<button onClick={() => setConnecting(false)}>Cancel</button></>
              : <><Shield size={14} /> Areas are networks, shapes are devices, lines are the rules in your draft, not observed traffic</>}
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
            <div class="studio-steps"><p><b>1</b>Select a device or a network on the map and choose Connect to, or drag a rule from the tray onto the map.</p><p><b>2</b>Set source, destination and service.</p><p><b>3</b>Add the rule, then Review & apply to install it.</p></div>
            <div class="config-info"><Globe size={18} /><p>Use port forwarding when publishing a private IPv4 service through your router: an outside source, an internal host, and a public port.</p></div>
            <p class="inspector-note">Every shape is a real machine: the router in the middle, and each device the router has seen on a network, standing in that network’s area. Faint ones were seen before and are not there now. A rule to or from a network’s area covers the whole network; the ring around the router stands for any network. Select a rule’s marker to edit it. Every rule is also listed below the map.</p>
          </Show>
          <Show when={selected() && !draft() && !hostDraft() && chosen()}>
            <div class="section-title"><span class="eyebrow">SELECTED ENDPOINT</span><button class="icon-button" aria-label="Clear endpoint selection" onClick={() => { setSelected(null); setConnecting(false); }}><X size={16} /></button></div>
            <h3>{chosen()?.name}</h3>
            <code class="endpoint-address">{chosen()?.address || (chosen()?.zone === 'Any' ? 'All addresses in every zone' : 'All addresses in this zone')}</code>
            <p class="inspector-note">{chosen()?.zone === 'Any' ? 'Every network' : outside(chosen()!.zone) ? 'Outside your network' : 'Inside your network'} · {chosen()?.zone}<Show when={chosenNode()}>{n => <> · {nodeStatus(n(), Date.now() / 1000)}</>}</Show></p>
            <button class="button primary full" onClick={() => setConnecting(true)}><Link size={15} />{connecting() ? 'Choose destination on canvas' : 'Connect to…'}<ArrowRight size={15} /></button>
            <Show when={connecting()}>
              <label class="inspector-label">Or choose destination<select value="" onChange={e => e.currentTarget.value && choose(e.currentTarget.value)}><option value="">Select endpoint…</option><For each={options().filter(o => o.id !== selected())}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
            </Show>
            <Show when={hosts().find(h => h.id === selected())}>
              <button class="button full secondary-host" onClick={() => setHostDraft(structuredClone(hosts().find(h => h.id === selected())!))}>Edit host details</button>
              <button class="text-button remove-host" disabled={referenced(selected())} onClick={() => { props.onHosts(hosts().filter(h => h.id !== selected())); setSelected(null); }}>Remove host</button>
              <p class="inspector-note">{referenced(selected()) ? 'Remove the rules that use this host before deleting it.' : 'Removing a host takes its name and address reservation out of the configuration. The device stays on the map for as long as the router sees it.'}</p>
            </Show>
            <Show when={props.candidates.some(h => h.id === selected())}>
              <p class="inspector-note">The router found this device by itself. A rule that names it saves it as a host{props.candidates.find(h => h.id === selected())?.mac ? ' and reserves its address for it, so the rule keeps matching the same machine' : ''}.</p>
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
                  <Show when={!r().sourceHost}><label class="inspector-label narrow-address">Only this address there <span class="optional">optional</span><input placeholder="203.0.113.9, 2001:db8::/32" value={r().sourceAddress || ''} onInput={e => narrow('source', e.currentTarget.value)} /></label></Show>
                  <div class="direction-label"><ArrowRight size={14} /> Direction of initiated traffic</div>
                  <label class="inspector-label">To<select value={destinationId(r())} onChange={e => updateEndpoint('destination', e.currentTarget.value)}><For each={options()}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
                  <Show when={!r().destinationHost}><label class="inspector-label narrow-address">Only this address there <span class="optional">optional</span><input placeholder="203.0.113.9, 2001:db8::/32" value={r().destinationAddress || ''} onInput={e => narrow('destination', e.currentTarget.value)} /></label></Show>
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
          <DropRuleModal destination={dropDestination()} seed={seed()} hosts={everyHost()} zones={props.zones} onCancel={() => setDropSeed(null)}
            onCreate={(h, drawn) => {
              const result = adoptEndpoints(drawn, h ? [...hosts(), h] : hosts(), props.candidates, () => crypto.randomUUID());
              if (h || result.added.length) props.onHosts([...hosts(), ...(h ? [h] : []), ...result.added]);
              const r = result.rule;
              props.onRules([...props.rules, r]); setDropSeed(null); setSelected(null); openRule(r); setFeedback('Rule created in your draft. Review & apply to install it on the router.');
            }} />
        )}
      </Show>
    </section>
  );
}
