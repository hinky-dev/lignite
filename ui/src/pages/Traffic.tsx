// The history of connections through the router: who talked to whom, when and how much, by machine,
// country, site and company. The router does the recording and the counting; this page asks and shows.
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from 'solid-js';
import { RefreshCw, X } from 'lucide-solid';
import { api } from '../api';
import { cfg, toast, update } from '../store';
import { bytes, count, dateTime } from '../format';
import { Setting, Toggle, useLive, ZoneChecks } from '../ui';
import { zonesOf } from '../topology';
import { RuleLink, type Subject } from '../QuickRule';
import { serviceOf } from '../quickrule';
import { barAt, bars, countryName, destination, filterLabels, fullness, lasted, machineName, NO_FILTERS, question, serviceName, share, shouldAskAgain, SPANS, stepLabel, type Bar, type Filters, type Summary, type Top } from '../traffic';

const WIDTH = 900, HEIGHT = 150;

/** One of the four lists: the busiest of a kind, each row a bar as wide as its share, and a click away from a filter. */
function TopList(props: { title: string; rows: Top[]; name: (row: Top) => { name: string; detail?: string }; onPick: (row: Top) => void; picked: string; empty: string; rule?: (row: Top) => Subject | null }) {
  return (
    <section class="surface top-list">
      <div class="section-title"><h2>{props.title}</h2></div>
      <Show when={props.rows.length} fallback={<p class="section-note">{props.empty}</p>}>
        <ol>
          <For each={props.rows}>{row => {
            const n = props.name(row);
            return (
              <li>
                <button type="button" classList={{ picked: props.picked === row.key && row.key !== '' }} disabled={row.key === ''} onClick={() => props.onPick(row)} title={row.key === '' ? undefined : `Show only ${n.name}`}>
                  <i class="top-bar" style={{ width: `${share(row, props.rows)}%` }} />
                  <span class="top-name">{n.name}<Show when={n.detail}><small>{n.detail}</small></Show></span>
                  <span class="top-figures"><b>{bytes(row.bytesOut + row.bytesIn)}</b><small>{count(row.connections)} conn.</small></span>
                </button>
                <Show when={props.rule?.(row)}>{s => <RuleLink subject={s()} />}</Show>
              </li>
            );
          }}</For>
        </ol>
      </Show>
    </section>
  );
}

export default function Traffic() {
  const status = useLive('trafficStatus');
  const known = useLive('devices');
  const [span, setSpan] = createSignal(SPANS[1]);
  const [filters, setFilters] = createSignal<Filters>(NO_FILTERS);
  const [site, setSite] = createSignal('');
  const [data, setData] = createSignal<Summary | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [problem, setProblem] = createSignal('');
  const [busy, setBusy] = createSignal('');
  const [hover, setHover] = createSignal<Bar | null>(null);
  const seen = { newest: null as number | null, open: 0, asked: 0 };
  const devices = () => known.data()?.devices || [];
  const settings = () => cfg().traffic ?? { enabled: false, networks: [], days: 30, memoryMb: 1024 };
  const change = (patch: Partial<ReturnType<typeof settings>>) => update(c => { c.traffic = { ...settings(), ...patch }; });
  const localZones = () => zonesOf(cfg()).filter(z => z.kind !== 'wan');

  let asking = 0;
  async function ask() {
    const mine = ++asking;
    setLoading(true);
    try {
      const answer = await api.traffic(question(span().secs, filters(), Date.now() / 1000));
      if (mine !== asking) return; // a newer question is on its way
      setData(answer); setProblem('');
      seen.newest = status.data()?.newest ?? null; seen.open = status.data()?.open ?? 0; seen.asked = Date.now() / 1000;
    } catch (e) {
      if (mine === asking) setProblem(e instanceof Error ? e.message : String(e));
    } finally {
      if (mine === asking) setLoading(false);
    }
  }
  createEffect(on([span, filters], () => void ask()));
  // The router says when it has recorded something new; the view follows, without hurrying.
  createEffect(() => { if (shouldAskAgain(status.data(), seen, Date.now() / 1000)) void ask(); });
  // Typing a site's name asks once the typing pauses.
  let typing: number | undefined;
  const typeSite = (value: string) => { setSite(value); clearTimeout(typing); typing = window.setTimeout(() => setFilters(f => ({ ...f, site: value.trim() })), 350); };
  onCleanup(() => clearTimeout(typing));

  const pick = (key: keyof Filters, value: string) => { setFilters(f => ({ ...f, [key]: f[key] === value ? '' : value })); if (key === 'site') setSite(filters().site); };
  const drop = (key: keyof Filters) => { setFilters(f => ({ ...f, [key]: '' })); if (key === 'site') setSite(''); };
  const labels = () => filterLabels(filters(), devices(), data()?.owners || []);
  const graph = createMemo(() => bars(data()?.timeline || [], WIDTH, HEIGHT));
  const machine = (key: string) => machineName(key, devices());
  /** A machine's IPv4 address, which is what a rule knows it by: from its hardware address, or the address itself. */
  const addressOf = (key: string | null | undefined) => (key ? devices().find(d => d.mac === key)?.address || (key.includes('.') ? key : null) : null);
  /** What a rule about a connection's far end would start from. Incoming connections name the port the outside saw, which a rule does not. */
  const ruleFor = (f: Summary['flows'][number]): Subject => ({
    address: f.remote, name: f.name, site: f.site,
    peer: { address: addressOf(f.device) || f.local, name: machine(f.device || f.local).name },
    service: f.dir === 'in' ? null : serviceOf(f.proto, f.port), direction: f.dir === 'in' ? 'from' : 'to',
  });
  const recording = () => !!status.data()?.enabled;
  const has = () => (status.data()?.connections ?? 0) > 0 || (status.data()?.open ?? 0) > 0;

  async function run(what: string, action: () => Promise<unknown>, done: string) {
    if (busy()) return;
    setBusy(what); setProblem('');
    try { await action(); toast(done); await status.refresh(); await ask(); } catch (e) { setProblem(e instanceof Error ? e.message : String(e)); } finally { setBusy(''); }
  }
  const clear = () => { if (confirm('Forget every recorded connection? This cannot be undone.')) void run('clear', () => api.trafficClear(), 'The history is empty.'); };

  return (
    <div class="traffic-page">
      <section class="surface">
        <div class="section-title"><h2>Recording</h2><span class="tiny-tag">{recording() ? (status.data()?.collecting ? 'RECORDING' : 'STARTING') : 'OFF'}</span></div>
        <Setting title="Keep a history of connections" note="Which machine connected to which address, when and how much: never what was said. It is a record of what everyone on these networks does online, so tell them. It stays on this router.">
          <Toggle label="Keep a history of connections" checked={settings().enabled} onChange={v => change({ enabled: v })} />
        </Setting>
        <Show when={settings().enabled}>
          <Setting title="Networks" note="Whose machines are recorded. None ticked means every local network.">
            <ZoneChecks zones={localZones()} value={settings().networks} onChange={v => change({ networks: v })} />
          </Setting>
          <div class="form-grid plain">
            <label class="field">Keep for (days)<input inputmode="numeric" value={String(settings().days)} onInput={e => change({ days: Number(e.currentTarget.value.replace(/\D/g, '')) || 0 })} /></label>
            <label class="field">Memory for it (MB)<input inputmode="numeric" value={String(settings().memoryMb)} onInput={e => change({ memoryMb: Number(e.currentTarget.value.replace(/\D/g, '')) || 0 })} /><small>About ten thousand connections fit in a megabyte. When it is full, the oldest make room.</small></label>
          </div>
        </Show>
        <Show when={settings().enabled !== !!cfg().traffic?.enabled || (settings().enabled && !recording())}><p class="section-note">Review &amp; apply to {settings().enabled ? 'start' : 'stop'} recording.</p></Show>
        <Show when={status.data()?.problem}><p class="connection-error" role="alert">{status.data()!.problem}</p></Show>
        <Show when={status.data()}>{s => (
          <p class="section-note">
            {count(s().connections)} connections held{s().oldest ? `, the oldest from ${dateTime(s().oldest)}` : ''}; {s().open} open now. Using {bytes(s().memoryBytes)} of memory, {fullness(s())}% of the room allowed.
            {' '}<Show when={s().geo.loaded} fallback={<>Countries and companies are not known yet: the tables have not been downloaded{s().geo.error ? ` (${s().geo.error})` : ''}.</>}>Countries and companies from the tables of {s().geo.month}.</Show>
          </p>
        )}</Show>
        <div class="button-row">
          <button class="button" disabled={!!busy()} onClick={() => run('tables', () => api.trafficTables(), 'The tables are up to date.')}>{busy() === 'tables' ? 'Downloading…' : 'Download the tables now'}</button>
          <button class="button" disabled={!!busy() || !has()} onClick={clear}>Forget the history</button>
        </div>
      </section>

      <Show when={has() || recording()}>
        <div class="traffic-controls">
          <div class="span-choice" role="radiogroup" aria-label="How far back to look">
            <For each={SPANS}>{s => <button type="button" role="radio" aria-checked={span().id === s.id} onClick={() => setSpan(s)}>{s.label}</button>}</For>
          </div>
          <input class="site-search" type="search" placeholder="Part of a site’s name…" aria-label="Show only sites whose name contains" value={site()} onInput={e => typeSite(e.currentTarget.value)} />
          <div class="filter-chips">
            <For each={labels()}>{l => <span class="chip">{l.label}<button type="button" aria-label={`Remove: ${l.label}`} onClick={() => drop(l.key)}><X size={11} /></button></span>}</For>
          </div>
          <button class="button" disabled={loading()} onClick={() => void ask()}><RefreshCw size={13} />{loading() ? 'Asking…' : 'Ask again'}</button>
        </div>
        <Show when={problem()}><p class="connection-error" role="alert">{problem()}</p></Show>

        <Show when={data()}>{d => (<>
          <section class="metrics traffic-metrics">
            <div class="metric"><div class="metric-title">CONNECTIONS</div><div class="metric-number">{count(d().connections)}</div><div class="metric-foot">{d().open} still open</div></div>
            <div class="metric"><div class="metric-title">RECEIVED</div><div class="metric-number">{bytes(d().bytesIn)}</div><div class="metric-foot">by local machines</div></div>
            <div class="metric"><div class="metric-title">SENT</div><div class="metric-number">{bytes(d().bytesOut)}</div><div class="metric-foot">by local machines</div></div>
            <div class="metric"><div class="metric-title">WITHOUT A NAME</div><div class="metric-number">{count(d().unnamed)}</div><div class="metric-foot">the machine did not ask this router</div></div>
          </section>

          <section class="surface">
            <div class="section-title"><h2>Over time</h2><span class="tiny-tag">DATA MOVED PER {lasted(d().bucketSecs).toUpperCase()}</span></div>
            <div class="traffic-graph" role="img" aria-label={`Data moved over time, in steps of ${lasted(d().bucketSecs)}. The busiest step moved ${bytes(Math.max(0, ...d().timeline.map(b => b.bytesIn + b.bytesOut)))}. The figures are in the lists below.`}
              onPointerMove={e => { const r = e.currentTarget.getBoundingClientRect(); setHover(r.width ? barAt(graph().bars, ((e.clientX - r.left) / r.width) * WIDTH, WIDTH) : null); }} onPointerLeave={() => setHover(null)}>
              <span class="graph-top">{bytes(graph().top)}</span>
              <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" aria-hidden="true">
                <For each={graph().bars}>{b => <rect x={b.x} y={b.y} width={b.w} height={b.h} class="graph-bar" classList={{ picked: hover()?.bucket.time === b.bucket.time }} />}</For>
              </svg>
              <Show when={hover()}>{b => (
                <span class="spark-tip" classList={{ right: b().x > WIDTH * 0.7, left: b().x < WIDTH * 0.3 }} style={{ left: `${((b().x + b().w / 2) / WIDTH) * 100}%` }}>
                  {stepLabel(b().bucket.time, d().bucketSecs)} · {bytes(b().bucket.bytesIn)} received, {bytes(b().bucket.bytesOut)} sent · {count(b().bucket.connections)} conn.
                </span>
              )}</Show>
              <div class="graph-axis"><span>{stepLabel(d().timeline[0]?.time ?? d().from, d().bucketSecs)}</span><span>{stepLabel(d().to, d().bucketSecs)}</span></div>
            </div>
            <p class="section-note">A connection is counted where it ended, with everything it moved.</p>
          </section>

          <div class="top-grid">
            <TopList title="Countries" rows={d().countries} picked={filters().country} empty="No connections in this span." name={r => ({ name: countryName(r.key), detail: r.key })} onPick={r => pick('country', r.key)} />
            <TopList title="Sites" rows={d().sites} picked={filters().site} empty="No names in this span." name={r => ({ name: r.key })} onPick={r => pick('site', r.key)} rule={r => (r.key ? { name: r.key, site: r.key } : null)} />
            <TopList title="Companies" rows={d().owners} picked={filters().owner} empty="No connections in this span." name={r => ({ name: r.label || (r.key ? `Network ${r.key}` : 'Not known'), detail: r.key ? `AS${r.key}` : undefined })} onPick={r => pick('owner', r.key)} />
            <TopList title="Machines" rows={d().devices} picked={filters().device} empty="No connections in this span." name={r => machine(r.key)} onPick={r => pick('device', r.key)} rule={r => (addressOf(r.key) ? { address: addressOf(r.key), name: machine(r.key).name, direction: 'from' } : null)} />
          </div>

          <section class="surface rule-surface">
            <div class="section-title"><div class="rule-title"><h2>Connections</h2><span class="count-badge">{count(d().connections)}</span></div><span class="tiny-tag">NEWEST FIRST</span></div>
            <div class="table-scroll">
              <table class="traffic-table">
                <thead><tr><th>ENDED</th><th>MACHINE</th><th>TO</th><th>FOR</th><th>COUNTRY</th><th>COMPANY</th><th class="number">SENT</th><th class="number">RECEIVED</th><th class="number">LASTED</th><th /></tr></thead>
                <tbody>
                  <For each={d().flows}>{f => (
                    <tr>
                      <td>{f.open ? <span class="open-mark">open</span> : dateTime(f.end)}</td>
                      <td><button type="button" class="text-button" onClick={() => pick('device', f.device || f.local)}>{machine(f.device || f.local).name}</button><Show when={f.network}><small>{f.network}</small></Show></td>
                      <td>{f.dir === 'in' ? '← ' : ''}<Show when={f.site} fallback={<code>{f.remote}</code>}><button type="button" class="text-button" title={f.name || ''} onClick={() => pick('site', f.site!)}>{destination(f)}</button><small><code>{f.remote}</code></small></Show></td>
                      <td>{serviceName(f.port, f.proto)}</td>
                      <td><Show when={f.country} fallback="—"><button type="button" class="text-button" onClick={() => pick('country', f.country!)}>{countryName(f.country)}</button></Show></td>
                      <td><Show when={f.owner} fallback="—"><button type="button" class="text-button" onClick={() => pick('owner', String(f.owner))}>{f.ownerName || `AS${f.owner}`}</button></Show></td>
                      <td class="number">{bytes(f.bytesOut)}</td>
                      <td class="number">{bytes(f.bytesIn)}</td>
                      <td class="number">{lasted(f.secs)}</td>
                      <td><RuleLink subject={ruleFor(f)} /></td>
                    </tr>
                  )}</For>
                </tbody>
              </table>
            </div>
            <Show when={!d().flows.length}><p class="section-note padded">Nothing in this span{labels().length ? ' matches what is picked' : ''}.</p></Show>
            <Show when={d().connections > d().flows.length}><p class="section-note padded">The newest {d().flows.length} of {count(d().connections)} are listed. The totals and lists above are of all of them.</p></Show>
          </section>
        </>)}</Show>
      </Show>

      <p class="section-note traffic-credit">
        A country is where an address is registered, which for a large network is not always where the server is. Names come from what machines ask this router’s DNS; a machine that looks names up elsewhere shows by address only. Encrypted traffic is never opened.
        {' '}<a href="https://db-ip.com" target="_blank" rel="noreferrer">IP Geolocation by DB-IP</a>.
      </p>
    </div>
  );
}
