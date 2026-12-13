import { createSignal, createMemo, For, Show, onMount, onCleanup } from 'solid-js';
import { X, ArrowRight, Plus } from 'lucide-solid';
import { positionInRegion, type Host, ruleFromConnection, endpoint, validIPv4, validPort, validPortSpec, zoneLayout, type ZoneInfo } from './topology';
import type { Rule } from './policy';

export default function DropRuleModal(props: { destination?: string; seed: Host; hosts: Host[]; zones: ZoneInfo[]; onCancel: () => void; onCreate: (host: Host | null, rule: Rule) => void }) {
  let dialog!: HTMLDialogElement;
  const layout = () => zoneLayout(props.zones.map(z => z.name));
  const outside = (zone: string) => props.zones.find(z => z.name === zone)?.kind === 'wan';
  const firstInside = () => props.hosts.find(h => !outside(h.zone))?.id || `zone:${props.zones.find(z => z.kind !== 'wan')?.name || 'Any'}`;
  const [source, setSource] = createSignal('new'), [host, setHost] = createSignal({ ...props.seed }), [destination, setDestination] = createSignal(props.destination || firstInside()),
    [name, setName] = createSignal(''), [protocol, setProtocol] = createSignal<Rule['protocol']>('TCP'), [port, setPort] = createSignal('443'), [action, setAction] = createSignal<Rule['action']>('Allow'),
    [nat, setNat] = createSignal(false), [publicIP, setPublicIP] = createSignal('Any'), [publicPort, setPublicPort] = createSignal('443'), [error, setError] = createSignal('');
  const opts = () => [...props.hosts.map(h => ({ id: h.id, name: `${h.name} · ${h.address}` })), ...[...props.zones.map(z => z.name), 'Any'].map(z => ({ id: `zone:${z}`, name: `${z} network` }))];
  const sourceZone = () => (source() === 'new' ? host().zone : endpoint(source(), props.hosts, layout()).zone);
  const canNat = createMemo(() => {
    const to = endpoint(destination(), props.hosts, layout());
    return outside(sourceZone()) && !!to.address && !outside(to.zone) && action() === 'Allow' && ['TCP', 'UDP'].includes(protocol());
  });
  onMount(() => dialog.showModal());
  onCleanup(() => dialog.close());

  function submit(e: SubmitEvent) {
    e.preventDefault();
    setError('');
    let newHost: Host | null = null;
    if (source() === 'new') {
      if (!host().name.trim() || !validIPv4(host().address)) { setError('Enter a host name and a valid IPv4 address.'); return; }
      if (props.hosts.some(h => h.address === host().address)) { setError('This address already exists. Choose its host in the source list.'); return; }
      newHost = { ...host(), name: host().name.trim(), position: positionInRegion(host().zone, props.hosts.filter(h => h.zone === host().zone).length, layout()) };
    }
    const actualPort = ['Any', 'ICMP'].includes(protocol()) ? 'Any' : port().trim();
    if (!validPortSpec(actualPort)) { setError('Destination port must be Any, a port from 1–65535, or a range such as 8000-8100.'); return; }
    const r = ruleFromConnection(newHost?.id || source(), destination(), newHost ? [...props.hosts, newHost] : props.hosts, layout());
    r.name = name().trim() || r.name; r.protocol = protocol(); r.port = actualPort; r.action = action();
    if (nat() && canNat()) {
      const publicAddress = publicIP().trim() || 'Any';
      if ((publicAddress !== 'Any' && !validIPv4(publicAddress)) || !validPort(publicPort()) || !validPort(actualPort)) { setError('Port forwarding needs a public address of Any or an IPv4 address, and single numeric public and destination ports.'); return; }
      r.nat = { publicAddress, publicPort: publicPort() };
    }
    props.onCreate(newHost, r);
  }

  return (
    <dialog ref={dialog} class="drop-rule-dialog" aria-labelledby="drop-rule-title" onCancel={e => { e.preventDefault(); props.onCancel(); }}>
      <div class="section-title"><div><span class="eyebrow">DROPPED ON TOPOLOGY</span><h2 id="drop-rule-title">New firewall rule</h2></div><button class="icon-button" aria-label="Cancel new rule" onClick={props.onCancel}><X size={19} /></button></div>
      <Show when={props.destination}><div class="drop-target-summary"><ArrowRight size={14} />Destination prefilled: <strong>{endpoint(props.destination!, props.hosts, layout()).name}</strong></div></Show>
      <p class="dialog-intro">Configure the connection below. The host and rule appear on the topology only when you create the rule.</p>
      <form onSubmit={submit}>
        <label>Rule name <span class="optional">optional</span><input autofocus maxlength={100} placeholder="e.g. Remote access to application" value={name()} onInput={e => setName(e.currentTarget.value)} /></label>
        <div class="drop-rule-columns">
          <div>
            <div class="drop-section-label">01 · SOURCE</div>
            <label>Source endpoint<select value={source()} onChange={e => setSource(e.currentTarget.value)}><option value="new">New host…</option><For each={opts()}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
            <Show when={source() === 'new'}>
              <label>Host name<input required maxlength={48} placeholder="Remote laptop" value={host().name} onInput={e => setHost({ ...host(), name: e.currentTarget.value })} /></label>
              <label>Host IPv4 address<input required placeholder="198.51.100.25" value={host().address} onInput={e => setHost({ ...host(), address: e.currentTarget.value })} /></label>
              <label>Source zone<select value={host().zone} onChange={e => setHost({ ...host(), zone: e.currentTarget.value })}><For each={props.zones}>{z => <option value={z.name}>{z.kind === 'wan' ? `${z.name} · outside network` : z.name}</option>}</For></select></label>
            </Show>
          </div>
          <div>
            <div class="drop-section-label">02 · DESTINATION & SERVICE</div>
            <label>Destination endpoint<select value={destination()} onChange={e => setDestination(e.currentTarget.value)}><For each={opts()}>{o => <option value={o.id}>{o.name}</option>}</For></select></label>
            <div class="form-grid">
              <label>Protocol<select value={protocol()} onChange={e => setProtocol(e.currentTarget.value as Rule['protocol'])}><option>TCP</option><option>UDP</option><option>ICMP</option><option>Any</option></select></label>
              <label>Destination port<input required disabled={['Any', 'ICMP'].includes(protocol())} value={['Any', 'ICMP'].includes(protocol()) ? 'Any' : port()} onInput={e => setPort(e.currentTarget.value)} /></label>
            </div>
            <label>Action<select value={action()} onChange={e => setAction(e.currentTarget.value as Rule['action'])}><option>Allow</option><option>Block</option></select></label>
            <Show when={canNat()}>
              <label class="drop-check"><input type="checkbox" checked={nat()} onChange={e => setNat(e.currentTarget.checked)} />Port forward (DNAT)</label>
              <Show when={nat()}>
                <label>Router public IPv4<input required value={publicIP()} onInput={e => setPublicIP(e.currentTarget.value)} /></label>
                <label>Public port<input required value={publicPort()} onInput={e => setPublicPort(e.currentTarget.value)} /></label>
                <p class="inspector-note">Public port → selected host’s destination port. Use Any for whatever address the WAN interface currently holds.</p>
              </Show>
            </Show>
          </div>
        </div>
        <Show when={error()}><p role="alert" class="connection-error">{error()}</p></Show>
        <div class="drop-modal-footer"><span>Added to your draft · nothing changes on the router until you apply</span><button type="button" class="button" onClick={props.onCancel}>Cancel</button><button type="submit" class="button primary"><Plus size={15} />Create rule<ArrowRight size={14} /></button></div>
      </form>
    </dialog>
  );
}
