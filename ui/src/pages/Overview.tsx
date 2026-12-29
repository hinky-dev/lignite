import { createMemo, createSignal, For, Show } from 'solid-js';
import { Activity, AlertTriangle, ArrowDownLeft, ArrowRight, ArrowUpRight, Ban, Globe, Network, RotateCcw, Shield, X } from 'lucide-solid';
import NetworkMap from '../NetworkMap';
import { api } from '../api';
import { shadowed } from '../policy';
import { cfg, meta, pending, selectedNode, selectedZone, setPage, setSelectedNode, setSelectedZone, status, statusError, zones } from '../store';
import { useMap } from '../mapData';
import { nodeStatus } from '../map';
import { zoneColor } from '../topology';
import { setEditRequest } from './Firewall';
import { setSimOpen, simResult } from '../Simulator';
import { clock, duration, rate, rateText, speed } from '../format';
import { useLive } from '../ui';
import { loadMeter, memoryMeter, swapMeter, type Meter } from '../system';

export default function Overview() {
  const [reset, setReset] = createSignal(0);
  const alerts = useLive('alerts');
  const dns = useLive('dnsStats');
  const rules = () => cfg().rules;
  const conflicts = createMemo(() => rules().filter((_, i) => shadowed(rules(), i)).length);
  const wan = createMemo(() => {
    const list = (status()?.interfaces || []).filter(i => i.kind === 'wan');
    return { rx: list.reduce((n, i) => n + i.rxBps, 0), tx: list.reduce((n, i) => n + i.txBps, 0), up: list.some(i => i.up), count: list.length };
  });
  const peak = (key: 'rxBps' | 'txBps') => Math.max(0, ...(status()?.history || []).map(h => h[key]));
  const leases = () => status()?.leases || [];
  const localCount = () => zones().filter(z => z.kind !== 'wan').length;
  const map = useMap();
  const zoneNote = (name: string, kind: string) => {
    if (kind === 'wan') return 'Internet';
    if (kind === 'vpn') return 'Tunnel';
    const n = map.nodes().filter(d => d.zone === name).length;
    return `${n} device${n === 1 ? '' : 's'}`;
  };
  const toggleZone = (z: string) => { setSelectedNode(null); setSelectedZone(selectedZone() === z ? null : z); };
  const picked = () => map.nodes().find(n => n.id === selectedNode());
  /** A click on the map: a network filters by it, a device picks it. */
  function choose(id: string) {
    if (id === 'zone:Any') return;
    if (id.startsWith('zone:')) return toggleZone(id.slice(5));
    setSelectedZone(null);
    setSelectedNode(selectedNode() === id ? null : id);
  }
  const about = () => {
    const n = picked();
    if (n) return `${n.name} · ${[n.address, n.zone].filter(Boolean).join(' · ')} · ${nodeStatus(n, Date.now() / 1000)}`;
    return selectedZone() ? `${selectedZone()} selected · its rules stand out, and the firewall table shows them` : 'Areas are your networks, shapes are the devices on them, lines are firewall rules';
  };
  const events = createMemo(() => {
    const out: Array<{ key: string; kind: 'block' | 'alert'; title: string; detail: string; time: number | string; order: number }> = [];
    for (const a of alerts.data()?.alerts || []) {
      const order = typeof a.time === 'number' ? a.time : Date.parse(a.time) / 1000 || 0;
      out.push({ key: `a${order}${a.signature}${a.source}`, kind: /block|drop|reject/i.test(a.action) ? 'block' : 'alert', title: `${a.source} → ${a.destination}`, detail: `${a.signature} · ${a.action}`, time: a.time, order });
    }
    for (const q of (dns.data()?.recent || []).filter(q => q.blocked)) out.push({ key: `d${q.time}${q.domain}${q.client}`, kind: 'block', title: q.domain, detail: `DNS query from ${q.client} blocked`, time: q.time, order: q.time });
    return out.sort((a, b) => b.order - a.order).slice(0, 6);
  });
  // One named reading against its limit: name, bar, figure. The bar's colour
  // follows the level, and a level worth remarking on is also said in words.
  const meterRow = (name: string, m: Meter) => (
    <div class="meter-row" title={`${name}: ${m.figure}${m.note ? ` · ${m.note}` : ''}`}>
      <span class="meter-name">{name}</span>
      <div class={`meter-track ${m.level}`} role="meter" aria-label={name} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(m.fraction * 100)} aria-valuetext={m.figure}><div class="meter-fill" style={{ width: `${Math.max(m.fraction > 0 ? 1.5 : 0, m.fraction * 100)}%` }} /></div>
      <span class="meter-figure">{m.figure}<Show when={m.note}><small class={`meter-note ${m.level}`}><AlertTriangle size={10} />{m.note}</small></Show></span>
    </div>
  );
  const metric = (title: string, value: string, unit: string, sub: string, icon: any) => (
    <div class="metric"><div class="metric-title">{title}{icon}</div><div class="metric-number">{value}<span>{unit}</span></div><div class="metric-foot">{sub}</div></div>
  );

  return (
    <>
      <section class="metrics">
        {metric('WAN DOWNLOAD', status() ? rate(wan().rx).value : '—', status() ? rate(wan().rx).unit : '', status() ? `Peak ${rateText(peak('rxBps'))} in recent samples` : 'Waiting for the router', <ArrowDownLeft size={17} />)}
        {metric('WAN UPLOAD', status() ? rate(wan().tx).value : '—', status() ? rate(wan().tx).unit : '', status() ? `Peak ${rateText(peak('txBps'))} in recent samples` : 'Waiting for the router', <ArrowUpRight size={17} />)}
        {metric('CONNECTED DEVICES', status() ? String(leases().length) : '—', 'devices', `DHCP leases across ${localCount()} local network${localCount() === 1 ? '' : 's'}`, <Network size={17} />)}
        {metric('FIREWALL POLICY', String(rules().filter(r => r.enabled).length), 'rules', conflicts() ? `${conflicts()} shadowed rule${conflicts() > 1 ? 's need' : ' needs'} your attention` : 'No shadowed rules', <Shield size={17} />)}
      </section>
      <div class="sample-note">
        <Show when={status()} fallback={<><span /> {statusError() || 'Loading live state…'}</>}>
          <span /> Live from the router · up {duration(status()!.system.uptimeSecs)}
        </Show>
      </div>
      <section class="visual-grid">
        <div class="network-panel">
          <div class="panel-header">
            <div><h2>Network map<span class="tiny-tag">3D VIEW</span></h2><p>{about()}</p></div>
            <button class="icon-button dark" aria-label="Reset 3D view" onClick={() => setReset(v => v + 1)}><RotateCcw size={16} /></button>
          </div>
          <div class="scene-wrap">
            <NetworkMap zones={zones()} nodes={map.nodes()} rules={rules()} routerName={cfg().system.hostname} reset={reset()}
              selected={picked()?.id || (selectedZone() ? `zone:${selectedZone()}` : null)} onEndpoint={choose}
              trace={simResult() ? { source: simResult()!.source, destination: simResult()!.destination, rule: simResult()!.rule?.id } : null}
              caption={simResult() ? 'PREDICTED CONNECTION' : 'LIVE DEVICES · DRAFT RULES'}
              onRule={r => { setEditRequest({ ...r }); setPage('Firewall'); }} />
          </div>
          <div class="zone-bar">
            <For each={zones()}>{(z, i) => <button classList={{ chosen: selectedZone() === z.name }} onClick={() => toggleZone(z.name)}><span class="zone-dot" style={{ background: zoneColor(i()) }} />{z.name}<small>{zoneNote(z.name, z.kind)}</small></button>}</For>
            <Show when={selectedZone() || picked()}><button class="clear-zone" onClick={() => { setSelectedZone(null); setSelectedNode(null); }} aria-label="Clear selection"><X size={14} /></button></Show>
          </div>
        </div>
        <aside class="insights">
          <div class="section-title"><h2>Network health</h2><span class="tiny-tag">{meta().applied ? 'LIVE' : 'NOT APPLIED'}</span></div>
          <div class="health-score"><div class="health-ring"><Shield size={27} /></div><div><strong>{conflicts() ? 'Attention needed' : 'Policy looks clear'}</strong><p>{conflicts() ? `${conflicts()} shadowed rule${conflicts() > 1 ? 's' : ''} detected` : 'No shadowed rules detected'}</p></div></div>
          <div class="health-line"><span>Default policy</span><b>Block</b></div>
          <div class="health-line"><span>Rule processing</span><b>First match</b></div>
          <div class="health-line"><span>Upstream link</span><b classList={{ amber: !!status() && !wan().up }}>{!status() ? '—' : wan().up ? 'Up' : wan().count ? 'Down' : 'No WAN network'}</b></div>
          <div class="health-line"><span>Configuration</span><b classList={{ amber: pending() || !meta().applied }}>{pending() ? 'Unapplied changes' : meta().applied ? 'Applied' : 'Not yet applied'}</b></div>
          <Show when={conflicts() > 0}>
            <div class="warning-card"><div><span class="warning-dot">!</span><strong>A rule is being shadowed</strong></div><p>An earlier rule takes precedence. Some intended traffic may never reach its allowance.</p><button onClick={() => { setSelectedZone(null); setPage('Firewall'); }}>Inspect rules <ArrowRight size={14} /></button></div>
          </Show>
          <div class="insight-bottom"><span class="eyebrow">VERIFY BEFORE YOU APPLY</span><h3>Follow the packet.</h3><p>Trace a connection through your draft policy and see what decides its fate.</p><button class="button full" onClick={() => setSimOpen(true)}>Open packet simulator <ArrowUpRight size={15} /></button></div>
        </aside>
      </section>
      <section class="overview-bottom">
        <div class="surface">
          <div class="section-title"><h2>Interfaces</h2><button class="text-button" onClick={() => setPage('Networks')}>Configure <ArrowUpRight size={14} /></button></div>
          <For each={status()?.interfaces || []}>
            {n => (
              <button class="interface-row" onClick={() => setSelectedZone(n.zone)}>
                <span class={`interface-icon zone-${Math.max(0, zones().findIndex(z => z.name === n.zone)) % 4}`}><Globe size={17} /></span>
                <div><strong>{n.zone}</strong><small>{n.ifname}{n.present ? ` · ↓ ${rateText(n.rxBps)} ↑ ${rateText(n.txBps)}` : ' · not present'}</small></div>
                <code>{n.addresses[0] || 'no address'}</code><span class="link-speed">{speed(n.speedMbps)}</span>
                <span class="up-badge" classList={{ down: !n.up }}>{n.up ? 'Up' : 'Down'}</span>
              </button>
            )}
          </For>
          <Show when={!status()?.interfaces.length}><div class="empty">{status() ? 'No networks are configured yet.' : statusError() || 'Loading…'}</div></Show>
        </div>
        <div class="surface">
          <div class="section-title"><h2>Activity</h2><span class="tiny-tag">IDS ALERTS · BLOCKED DNS</span></div>
          <For each={events()}>
            {e => <div class="event-row"><span class={`event-icon ${e.kind}`}>{e.kind === 'block' ? <Ban size={15} /> : <Activity size={15} />}</span><div><strong>{e.title}</strong><small>{e.detail}</small></div><time>{clock(e.time)}</time></div>}
          </For>
          <Show when={!events().length}><div class="empty">{alerts.error() || dns.error() || 'Nothing to report. Intrusion alerts and blocked DNS queries appear here.'}</div></Show>
        </div>
      </section>
      <section class="surface system-surface">
        <div class="section-title"><h2>System</h2><span class="tiny-tag">{status() ? `${status()!.system.cpuCount} ${status()!.system.cpuCount === 1 ? 'CORE' : 'CORES'} · UP ${duration(status()!.system.uptimeSecs).toUpperCase()}` : 'LOAD · MEMORY'}</span></div>
        <Show when={status()} fallback={<span class="muted-note">{statusError() || 'Loading…'}</span>}>
          <div class="meter-columns">
            <div class="meter-list">
              <h3>Load</h3>
              {meterRow('Last minute', loadMeter(status()!.system.load1, status()!.system.cpuCount))}
              {meterRow('Last 5 minutes', loadMeter(status()!.system.load5, status()!.system.cpuCount))}
              {meterRow('Last 15 minutes', loadMeter(status()!.system.load15, status()!.system.cpuCount))}
            </div>
            <div class="meter-list">
              <h3>Memory</h3>
              {meterRow('In use', memoryMeter(status()!.system.memTotalKb, status()!.system.memAvailableKb))}
              <Show when={swapMeter(status()!.system.swapTotalKb, status()!.system.swapFreeKb)} fallback={<p class="meter-aside">No swap space is configured.</p>}>
                {swap => meterRow('Swap', swap())}
              </Show>
            </div>
          </div>
        </Show>
        <p class="section-note">Load is the number of tasks running or waiting to run: at the number of cores every core is busy, and above it work queues up. Memory in use leaves out what the system only holds as cache and can give back at once.</p>
      </section>
      <section class="surface services-surface">
        <div class="section-title"><h2>Services</h2><span class="tiny-tag">SYSTEMD UNITS</span></div>
        <div class="service-grid">
          <For each={status()?.services || []}>
            {s => <div class="service-item"><span class="service-dot" classList={{ ok: s.active, bad: s.wanted && !s.active, off: !s.wanted && !s.active }} /><div><strong>{s.unit}</strong><small>{s.active ? (s.wanted ? 'Running' : 'Running, but not needed by this configuration') : s.wanted ? 'Not running' : 'Off'}</small></div></div>}
          </For>
          <Show when={!status()?.services.length}><span class="muted-note">{status() ? 'No services reported.' : 'Loading…'}</span></Show>
        </div>
      </section>
    </>
  );
}
