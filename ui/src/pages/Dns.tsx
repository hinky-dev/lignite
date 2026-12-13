import { createSignal, For, Index, Show } from 'solid-js';
import { Plus, RefreshCw, X } from 'lucide-solid';
import { api, type Counted } from '../api';
import { cfg, message, toast, update } from '../store';
import { clock, count, dateTime, percent } from '../format';
import { validIPv4 } from '../topology';
import { Setting, StringList, Toggle, usePoll, validDomain } from '../ui';

const domainCheck = (value: string) => (validDomain(value) ? '' : 'Enter a domain name such as ads.example.com.');

function TopList(props: { title: string; items: Counted[]; empty: string }) {
  const max = () => Math.max(1, ...props.items.map(i => i.count));
  return (
    <div class="top-list">
      <span class="eyebrow">{props.title}</span>
      <For each={props.items.slice(0, 8)}>
        {item => <div class="top-row"><code title={item.name}>{item.name}</code><span class="bar"><i style={{ width: `${(item.count / max()) * 100}%` }} /></span><b>{count(item.count)}</b></div>}
      </For>
      <Show when={!props.items.length}><span class="muted-note">{props.empty}</span></Show>
    </div>
  );
}

export default function Dns() {
  const stats = usePoll(api.dnsStats, 5000);
  const [refreshing, setRefreshing] = createSignal(false);
  const [list, setList] = createSignal({ name: '', url: '' }), [listError, setListError] = createSignal('');
  const [forwarder, setForwarder] = createSignal({ address: '', tlsName: '' }), [forwarderError, setForwarderError] = createSignal('');
  const [record, setRecord] = createSignal({ name: '', address: '' }), [recordError, setRecordError] = createSignal('');
  const dns = () => cfg().dns;
  const listState = (url: string) => stats.data()?.lists.find(l => l.url === url);

  async function refresh() {
    setRefreshing(true);
    try {
      const result = await api.dnsRefresh();
      const failed = result.lists.filter(l => l.error).length;
      toast(failed ? `Lists updated with ${failed} failure${failed > 1 ? 's' : ''}; ${count(result.entries)} domains blocked.` : `Lists updated; ${count(result.entries)} domains blocked.`);
      await stats.refresh();
    } catch (e) { toast(`Could not update lists: ${message(e)}`); } finally { setRefreshing(false); }
  }
  function addList() {
    const item = { name: list().name.trim(), url: list().url.trim() };
    if (!/^https?:\/\/[^\s"'<>]+$/.test(item.url)) return setListError('Enter the list’s http(s) URL.');
    if (dns().blocking.lists.some(l => l.url === item.url)) return setListError('This list is already present.');
    let host = item.url;
    try { host = new URL(item.url).hostname; } catch { return setListError('Enter the list’s http(s) URL.'); }
    update(c => { c.dns.blocking.lists.push({ name: item.name || host, url: item.url, enabled: true }); });
    setList({ name: '', url: '' }); setListError('');
  }
  function addForwarder() {
    const item = { address: forwarder().address.trim(), tlsName: forwarder().tlsName.trim() };
    if (!validIPv4(item.address)) return setForwarderError('Enter the resolver’s IPv4 address, such as 1.1.1.1.');
    if (item.tlsName && !validDomain(item.tlsName)) return setForwarderError('The TLS name must be a host name, such as cloudflare-dns.com.');
    if (dns().forwarders.some(f => f.address === item.address)) return setForwarderError('This resolver is already listed.');
    update(c => { c.dns.forwarders.push(item.tlsName ? item : { address: item.address }); });
    setForwarder({ address: '', tlsName: '' }); setForwarderError('');
  }
  function addRecord() {
    const item = { name: record().name.trim().toLowerCase(), address: record().address.trim() };
    if (!validDomain(item.name)) return setRecordError('Enter a host name, such as nas or printer.lan.');
    if (!validIPv4(item.address)) return setRecordError('Enter the IPv4 address this name should resolve to.');
    if (dns().records.some(r => r.name === item.name)) return setRecordError('This name already has a record.');
    update(c => { c.dns.records.push(item); });
    setRecord({ name: '', address: '' }); setRecordError('');
  }

  return (
    <>
      <section class="metrics">
        <div class="metric"><div class="metric-title">QUERIES</div><div class="metric-number">{stats.data() ? count(stats.data()!.total) : '—'}<span>since start</span></div><div class="metric-foot">{stats.data()?.queryLog === false ? 'Query log is off' : 'Answered by this router'}</div></div>
        <div class="metric"><div class="metric-title">BLOCKED</div><div class="metric-number">{stats.data() ? count(stats.data()!.blocked) : '—'}<span>queries</span></div><div class="metric-foot">{stats.data() ? `${percent(stats.data()!.blocked, stats.data()!.total)} of all queries` : ' '}</div></div>
        <div class="metric"><div class="metric-title">BLOCKLIST</div><div class="metric-number">{stats.data() ? count(stats.data()!.listEntries) : '—'}<span>domains</span></div><div class="metric-foot">{stats.data()?.blocking ? 'Blocking is active' : 'Blocking is not active'}</div></div>
        <div class="metric"><div class="metric-title">RESOLVER</div><div class="metric-number small">{dns().mode === 'recursive' ? 'Recursive' : 'Forwarding'}</div><div class="metric-foot">{dns().mode === 'recursive' ? 'Resolves from the root servers, validating DNSSEC' : `${dns().forwarders.length} upstream resolver${dns().forwarders.length === 1 ? '' : 's'}`}</div></div>
      </section>
      <Show when={stats.error()}><div class="sample-note"><span /> Statistics unavailable: {stats.error()}</div></Show>

      <div class="page-grid">
        <section class="surface">
          <div class="section-title"><h2>Resolver</h2><span class="tiny-tag">UNBOUND + DNSMASQ</span></div>
          <label class="field">Upstream mode
            <select value={dns().mode} onChange={e => update(c => { c.dns.mode = e.currentTarget.value as 'recursive' | 'forward'; })}>
              <option value="recursive">Recursive — ask the authoritative servers directly</option>
              <option value="forward">Forward — send queries to the resolvers below</option>
            </select>
          </label>
          <Show when={dns().mode === 'forward'}>
            <div class="list-editor">
              <For each={dns().forwarders}>
                {f => <div class="list-row"><code>{f.address}</code><span class="muted-note">{f.tlsName ? `DNS over TLS · ${f.tlsName}` : 'Plain DNS'}</span><button class="icon-button" aria-label={`Remove ${f.address}`} onClick={() => update(c => { c.dns.forwarders = c.dns.forwarders.filter(x => x.address !== f.address); })}><X size={13} /></button></div>}
              </For>
              <Show when={!dns().forwarders.length}><div class="connection-warning">Forward mode needs at least one resolver.</div></Show>
              <div class="inline-add">
                <input aria-label="Resolver address" placeholder="1.1.1.1" value={forwarder().address} onInput={e => setForwarder({ ...forwarder(), address: e.currentTarget.value })} />
                <input aria-label="TLS name" placeholder="TLS name (optional)" value={forwarder().tlsName} onInput={e => setForwarder({ ...forwarder(), tlsName: e.currentTarget.value })} />
                <button class="button" onClick={addForwarder}><Plus size={13} />Add</button>
              </div>
              <Show when={forwarderError()}><p class="connection-error" role="alert">{forwarderError()}</p></Show>
            </div>
          </Show>
          <Setting title="Intercept DNS" note="Redirect DNS that devices send to other resolvers back to this router, so blocking cannot be bypassed by a hard-coded server.">
            <Toggle label="Intercept DNS" checked={dns().intercept} onChange={v => update(c => { c.dns.intercept = v; })} />
          </Setting>
          <Setting title="Query log" note="Keep a log of queries. Required for the statistics on this page.">
            <Toggle label="Query log" checked={dns().queryLog} onChange={v => update(c => { c.dns.queryLog = v; })} />
          </Setting>
        </section>

        <section class="surface">
          <div class="section-title"><h2>Blocking</h2><Toggle label="Blocking" checked={dns().blocking.enabled} onChange={v => update(c => { c.dns.blocking.enabled = v; })} /></div>
          <p class="section-note">Domains on these lists get no answer. Lists are downloaded by the router from their original sources.</p>
          <div class="list-editor">
            <Index each={dns().blocking.lists}>
              {(l, i) => (
                <div class="list-row">
                  <Toggle label={`Use ${l().name}`} checked={l().enabled} onChange={v => update(c => { c.dns.blocking.lists[i].enabled = v; })} />
                  <div class="grow"><strong>{l().name}</strong><small title={l().url}>{l().url}</small>
                    <Show when={listState(l().url)}><small classList={{ 'text-error': !!listState(l().url)!.error }}>{listState(l().url)!.error ? `Failed: ${listState(l().url)!.error}` : `${count(listState(l().url)!.entries)} domains · updated ${dateTime(listState(l().url)!.updated)}`}</small></Show>
                  </div>
                  <button class="icon-button" aria-label={`Remove ${l().name}`} onClick={() => update(c => { c.dns.blocking.lists.splice(i, 1); })}><X size={13} /></button>
                </div>
              )}
            </Index>
            <Show when={!dns().blocking.lists.length}><span class="muted-note">No lists. Only the “always block” domains below are blocked.</span></Show>
            <div class="inline-add">
              <input aria-label="List name" placeholder="Name (optional)" value={list().name} onInput={e => setList({ ...list(), name: e.currentTarget.value })} />
              <input aria-label="List URL" class="grow" placeholder="https://example.com/hosts.txt" value={list().url} onInput={e => setList({ ...list(), url: e.currentTarget.value })} />
              <button class="button" onClick={addList}><Plus size={13} />Add</button>
            </div>
            <Show when={listError()}><p class="connection-error" role="alert">{listError()}</p></Show>
          </div>
          <button class="button" disabled={refreshing()} onClick={refresh}><RefreshCw size={13} />{refreshing() ? 'Updating…' : 'Update lists now'}</button>
          <p class="section-note">Update lists now re-downloads the lists of the configuration the router is running, not of your draft.</p>
        </section>

        <section class="surface">
          <div class="section-title"><h2>Always allow</h2><span class="tiny-tag">OVERRIDES LISTS</span></div>
          <p class="section-note">Never blocked, even when a list contains them.</p>
          <StringList label="Domain to allow" placeholder="example.com" value={dns().blocking.allow} check={domainCheck} onChange={v => update(c => { c.dns.blocking.allow = v; })} />
        </section>
        <section class="surface">
          <div class="section-title"><h2>Always block</h2><span class="tiny-tag">IN ADDITION TO LISTS</span></div>
          <p class="section-note">Blocked together with all of their subdomains.</p>
          <StringList label="Domain to block" placeholder="ads.example.com" value={dns().blocking.deny} check={domainCheck} onChange={v => update(c => { c.dns.blocking.deny = v; })} />
        </section>

        <section class="surface">
          <div class="section-title"><h2>Local records</h2><span class="tiny-tag">{cfg().system.domain}</span></div>
          <p class="section-note">Extra names this router answers itself. Devices with a DHCP lease are resolvable by their host name automatically.</p>
          <div class="list-editor">
            <For each={dns().records}>
              {r => <div class="list-row"><code>{r.name}</code><span class="muted-note">→</span><code>{r.address}</code><button class="icon-button push" aria-label={`Remove ${r.name}`} onClick={() => update(c => { c.dns.records = c.dns.records.filter(x => x.name !== r.name); })}><X size={13} /></button></div>}
            </For>
            <div class="inline-add">
              <input aria-label="Record name" placeholder="nas" value={record().name} onInput={e => setRecord({ ...record(), name: e.currentTarget.value })} />
              <input aria-label="Record address" placeholder="192.168.10.20" value={record().address} onInput={e => setRecord({ ...record(), address: e.currentTarget.value })} />
              <button class="button" onClick={addRecord}><Plus size={13} />Add</button>
            </div>
            <Show when={recordError()}><p class="connection-error" role="alert">{recordError()}</p></Show>
          </div>
        </section>

        <section class="surface">
          <div class="section-title"><h2>Top activity</h2><span class="tiny-tag">SINCE START</span></div>
          <div class="top-grid">
            <TopList title="MOST BLOCKED" items={stats.data()?.topBlocked || []} empty="Nothing blocked yet." />
            <TopList title="MOST QUERIED" items={stats.data()?.topDomains || []} empty="No queries seen yet." />
            <TopList title="BUSIEST CLIENTS" items={stats.data()?.topClients || []} empty="No clients seen yet." />
          </div>
        </section>
      </div>

      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Recent queries</h2><span class="count-badge">{stats.data()?.recent.length ?? 0}</span></div><span class="tiny-tag">OBSERVED</span></div>
        <div class="table-scroll limited">
          <table>
            <thead><tr><th>TIME</th><th>CLIENT</th><th>DOMAIN</th><th>RESULT</th></tr></thead>
            <tbody>
              <For each={[...(stats.data()?.recent || [])].sort((a, b) => b.time - a.time).slice(0, 100)}>
                {q => <tr><td><code>{clock(q.time)}</code></td><td><code>{q.client}</code></td><td>{q.domain}</td><td><span class={`action-badge ${q.blocked ? 'block' : 'allow'}`}>{q.blocked ? 'Blocked' : 'Answered'}</span></td></tr>}
              </For>
            </tbody>
          </table>
          <Show when={!stats.data()?.recent.length}><div class="empty">{stats.data()?.queryLog === false ? 'The query log is off on the running configuration.' : 'No queries recorded yet.'}</div></Show>
        </div>
      </section>
    </>
  );
}
