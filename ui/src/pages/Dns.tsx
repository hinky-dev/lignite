import { createSignal, For, Index, Show } from 'solid-js';
import { Plus, RefreshCw, X } from 'lucide-solid';
import { api, type Counted } from '../api';
import { RuleLink, type Subject } from '../QuickRule';
import { siteOf } from '../quickrule';
import { applied, cfg, message, toast, update } from '../store';
import { entryProblem, hostResult, newId, providers, secretProblem, splitNames, type DdnsEntry, type DdnsProvider } from '../ddns';
import { clock, count, dateTime, percent } from '../format';
import { validIPv4 } from '../topology';
import { Modal, Setting, StringList, Toggle, useLive, validDomain } from '../ui';

/** What a rule could be made from: an address for a client the log names by address, a name for anything else. */
const subjectOf = (text: string, kind: 'client' | 'name', refused = false): Subject => (kind === 'client' ? { address: text, direction: 'from' } : { name: text, site: siteOf(text), refused });

const domainCheck = (value: string) => (validDomain(value) ? '' : 'Enter a domain name such as ads.example.com.');

function TopList(props: { title: string; items: Counted[]; empty: string; kind: 'client' | 'name'; refused?: boolean }) {
  const max = () => Math.max(1, ...props.items.map(i => i.count));
  return (
    <div class="top-list">
      <span class="eyebrow">{props.title}</span>
      <For each={props.items.slice(0, 8)}>
        {item => <div class="top-row"><code title={item.name}>{item.name}</code><span class="bar"><i style={{ width: `${(item.count / max()) * 100}%` }} /></span><b>{count(item.count)}</b><RuleLink subject={subjectOf(item.name, props.kind, props.refused)} /></div>}
      </For>
      <Show when={!props.items.length}><span class="muted-note">{props.empty}</span></Show>
    </div>
  );
}

export default function Dns() {
  // ---- dynamic DNS ----
  type Account = { index: number | null; entry: DdnsEntry; names: string; secret: string; busy: boolean; error: string };
  const ddns = () => cfg().ddns;
  const ddnsLive = useLive('ddnsStatus');
  const [account, setAccount] = createSignal<Account | null>(null);
  const [checking, setChecking] = createSignal(false);
  /** Ids whose password was stored from this page since it loaded, before the router's own list catches up. */
  const [justStored, setJustStored] = createSignal<string[]>([]);
  const isStored = (id: string) => justStored().includes(id) || !!ddnsLive.data()?.stored.includes(id);
  const ddnsApplied = () => !!applied()?.ddns.enabled;
  const ddnsState = () => {
    if (!ddns().enabled) return { text: ddnsApplied() && ddnsLive.data()?.active ? 'Running until you apply' : 'Off', tone: ddnsApplied() ? 'pending' : 'down' };
    if (!ddnsApplied()) return { text: ddnsLive.data()?.installed === false ? 'Installed from Debian when you apply' : 'Starts when you apply', tone: 'pending' };
    if (!ddnsLive.data()) return { text: 'Checking…', tone: 'pending' };
    return ddnsLive.data()!.active ? { text: 'Running', tone: 'up' } : { text: 'Not running', tone: 'down' };
  };
  const openAccount = (index: number | null) => {
    const entry: DdnsEntry = index === null ? { id: newId(ddns().entries.map(e => e.id)), provider: 'duckdns', hostnames: [], ipv6: false } : structuredClone(ddns().entries[index]);
    setAccount({ index, entry, names: entry.hostnames.join(', '), secret: '', busy: false, error: '' });
  };
  const patchAccount = (p: Partial<Account>) => setAccount({ ...account()!, ...p, error: p.error ?? '' });
  const patchEntry = (p: Partial<DdnsEntry>) => patchAccount({ entry: { ...account()!.entry, ...p } });
  async function saveAccount(e: SubmitEvent) {
    e.preventDefault();
    const state = account()!;
    const spec = providers[state.entry.provider];
    // Only what this service uses goes into the configuration.
    const entry: DdnsEntry = { id: state.entry.id, provider: state.entry.provider, hostnames: splitNames(state.names), ipv6: spec.ipv6 && state.entry.ipv6 };
    if (spec.zone) entry.zone = (state.entry.zone || '').trim().toLowerCase();
    if (spec.login) entry.login = (state.entry.login || '').trim();
    if (spec.server) entry.server = (state.entry.server || '').trim().toLowerCase();
    const others = ddns().entries.filter((_, i) => i !== state.index).flatMap(x => x.hostnames);
    let problem = entryProblem(entry, others);
    if (!problem && (state.secret || !isStored(entry.id))) problem = secretProblem(state.secret) && `${spec.secret}: ${secretProblem(state.secret)}`;
    if (problem) return patchAccount({ error: problem });
    if (state.secret) {
      // The password or token goes straight to the router's own store. It is never part of the draft.
      patchAccount({ busy: true });
      try {
        await api.ddnsSetSecret(entry.id, state.secret);
        setJustStored([...justStored(), entry.id]);
      } catch (err) {
        return patchAccount({ busy: false, secret: '', error: `The router did not store it: ${message(err)}` });
      }
    }
    update(c => {
      // The first account switches the feature on: adding names and leaving it off is never what was meant.
      if (state.index === null && !c.ddns.entries.length) c.ddns.enabled = true;
      if (state.index === null) c.ddns.entries.push(entry); else c.ddns.entries[state.index] = entry;
    });
    setAccount(null);
    void ddnsLive.refresh();
  }
  function removeAccount() {
    const state = account()!;
    update(c => { c.ddns.entries.splice(state.index!, 1); });
    setAccount(null);
  }
  async function checkNow() {
    setChecking(true);
    try {
      await api.ddnsRefresh();
      toast('The updater is checking every name now. Results appear here within a minute.');
      await ddnsLive.refresh();
    } catch (err) {
      toast(message(err));
    } finally {
      setChecking(false);
    }
  }

  const stats = useLive('dnsStats');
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
            <TopList title="MOST BLOCKED" kind="name" refused items={stats.data()?.topBlocked || []} empty="Nothing blocked yet." />
            <TopList title="MOST QUERIED" kind="name" items={stats.data()?.topDomains || []} empty="No queries seen yet." />
            <TopList title="BUSIEST CLIENTS" kind="client" items={stats.data()?.topClients || []} empty="No clients seen yet." />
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
                {q => <tr><td><code>{clock(q.time)}</code></td><td><code>{q.client}</code><RuleLink subject={subjectOf(q.client, 'client')} /></td><td>{q.domain}<RuleLink subject={subjectOf(q.domain, 'name', q.blocked)} /></td><td><span class={`action-badge ${q.blocked ? 'block' : 'allow'}`}>{q.blocked ? 'Blocked' : 'Answered'}</span></td></tr>}
              </For>
            </tbody>
          </table>
          <Show when={!stats.data()?.recent.length}><div class="empty">{stats.data()?.queryLog === false ? 'The query log is off on the running configuration.' : 'No queries recorded yet.'}</div></Show>
        </div>
      </section>

      <section class="surface rule-surface">
        <div class="section-title">
          <div class="rule-title"><h2>Dynamic DNS</h2><span class="count-badge">{ddns().entries.reduce((n, e) => n + e.hostnames.length, 0)}</span><span class="up-badge" classList={{ down: ddnsState().tone === 'down', pending: ddnsState().tone === 'pending' }}>{ddnsState().text}</span></div>
          <div class="title-actions">
            <Toggle label="Dynamic DNS" checked={ddns().enabled} onChange={v => update(c => { c.ddns.enabled = v; })} />
            <button class="button primary" onClick={() => openAccount(null)}><Plus size={14} />Add names</button>
          </div>
        </div>
        <div class="media-settings">
          <p class="section-note">Keeps a name pointed at this router as your provider changes its address, so you can find home from outside: for a VPN, say. The address published is the one on the upstream port{ddnsLive.data()?.interface ? <> (<code>{ddnsLive.data()!.interface}</code>)</> : ''}, read from the port itself; no outside service is asked what it is. A name only says where the router is. Nothing on it becomes reachable that your firewall rules do not allow.</p>
        </div>
        <div class="table-scroll">
          <table>
            <thead><tr><th>NAME</th><th>SERVICE</th><th>LAST PUBLISHED</th><th>PASSWORD OR TOKEN</th><th /></tr></thead>
            <tbody>
              <Index each={ddns().entries}>
                {(e, i) => (
                  <For each={e().hostnames}>
                    {(host, j) => {
                      const live = () => (applied()?.ddns.entries.some(x => x.id === e().id && x.hostnames.includes(host)) && ddnsApplied() ? ddnsLive.data()?.hosts.find(h => h.entry === e().id && h.host === host) : undefined);
                      const state = () => (!ddnsApplied() || !applied()?.ddns.entries.some(x => x.id === e().id && x.hostnames.includes(host)) ? { text: 'Not applied yet', tone: 'pending' } : hostResult(live(), isStored(e().id), !!ddnsLive.data()?.active, Date.now() / 1000));
                      return (
                        <tr>
                          <td><button class="rule-name" onClick={() => openAccount(i)}>{host}{e().provider === 'duckdns' && !host.endsWith('.duckdns.org') ? '.duckdns.org' : ''}</button></td>
                          <td>{j() === 0 ? <><span class="zone-chip">{providers[e().provider].label}</span><Show when={e().ipv6}><span class="zone-chip spaced">IPv6 too</span></Show></> : <span class="muted-note">same account</span>}</td>
                          <td><span class="up-badge" classList={{ down: state().tone === 'down', pending: state().tone === 'pending' }}>{state().text}</span></td>
                          <td>{isStored(e().id) ? 'Stored on the router' : <span class="connection-error">Missing</span>}</td>
                          <td class="row-actions"><Show when={j() === 0}><button class="text-button" onClick={() => openAccount(i)}>Edit</button></Show></td>
                        </tr>
                      );
                    }}
                  </For>
                )}
              </Index>
            </tbody>
          </table>
          <Show when={!ddns().entries.length}><div class="empty">No names yet. Add one from Cloudflare, DuckDNS, No-IP or another dynamic DNS service.</div></Show>
        </div>
        <div class="table-footer">
          <span>Passwords and tokens are stored on the router, readable only by its administrator account. They are never shown again, and are not part of the configuration or its exports. The updater looks at the address every five minutes and tells the service only when it has changed. If this router sits behind another router, the address on its upstream port is a private one and publishing it is no use.</span>
          <button class="button" disabled={checking() || !ddnsLive.data()?.active} title="Check every name now instead of at the next round" onClick={checkNow}><RefreshCw size={13} />{checking() ? 'Checking…' : 'Check now'}</button>
        </div>
      </section>

      <Show when={account()}>
        {state => {
          const spec = () => providers[state().entry.provider];
          return (
            <Modal title={state().index === null ? 'Keep names up to date' : 'Edit names'} onClose={() => setAccount(null)} intro="One account with a dynamic DNS service, and the names it keeps pointed at this router.">
              <form onSubmit={saveAccount}>
                <div class="form-grid">
                  <label>Service
                    <select value={state().entry.provider} disabled={state().index !== null} onChange={e => patchEntry({ provider: e.currentTarget.value as DdnsProvider })}>
                      <For each={Object.entries(providers)}>{([value, p]) => <option value={value}>{p.label}</option>}</For>
                    </select>
                  </label>
                  <Show when={spec().zone}><label>Domain<input required placeholder="example.com" value={state().entry.zone || ''} onInput={e => patchEntry({ zone: e.currentTarget.value })} /></label></Show>
                  <Show when={spec().server}><label>Update server<input required placeholder="members.dyndns.org" value={state().entry.server || ''} onInput={e => patchEntry({ server: e.currentTarget.value })} /></label></Show>
                  <Show when={spec().login}><label>Account name<input required autocomplete="off" placeholder="you@example.org" value={state().entry.login || ''} onInput={e => patchEntry({ login: e.currentTarget.value })} /></label></Show>
                </div>
                <label>Names<input required placeholder={spec().placeholder} value={state().names} onInput={e => patchAccount({ names: e.currentTarget.value })} /></label>
                <p class="section-note">{spec().namesHelp} Separate several with commas.</p>
                <label>{spec().secret}<input type="password" autocomplete="new-password" placeholder={isStored(state().entry.id) ? 'Stored on the router. Leave empty to keep it.' : ''} value={state().secret} onInput={e => patchAccount({ secret: e.currentTarget.value })} /></label>
                <p class="section-note">{spec().secretHelp} It is sent to the router once, stored there, and never shown again.</p>
                <Show when={spec().ipv6}><label class="inspector-check"><input type="checkbox" checked={state().entry.ipv6} onChange={e => patchEntry({ ipv6: e.currentTarget.checked })} />Publish the router’s IPv6 address as well</label></Show>
                <Show when={state().error}><p class="connection-error" role="alert">{state().error}</p></Show>
                <div class="modal-actions">
                  <Show when={state().index !== null}><button type="button" class="button danger" onClick={removeAccount}>Remove</button></Show>
                  <button type="button" class="button" onClick={() => setAccount(null)}>Cancel</button>
                  <button type="submit" class="button primary" disabled={state().busy}>{state().busy ? 'Storing…' : state().index === null ? 'Add to draft' : 'Update draft'}</button>
                </div>
              </form>
            </Modal>
          );
        }}
      </Show>
    </>
  );
}
