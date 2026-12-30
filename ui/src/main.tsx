import { render } from 'solid-js/web';
import { createEffect, createMemo, createSignal, For, Match, on, onCleanup, onMount, Show, Switch, type JSX } from 'solid-js';
import { Activity, ArrowUpRight, Blocks, Check, ChevronRight, CircleHelp, Cpu, Download, EyeOff, FolderOpen, Globe, HardDrive, KeyRound, LayoutDashboard, LogOut, Monitor, Moon, Network, Plus, Puzzle, RotateCcw, Settings, Shield, ShieldAlert, Sun, Terminal, TriangleAlert, Users, VenetianMask, Wifi } from 'lucide-solid';
import { THEMES, themeName, type ThemeChoice } from './theme';
import { api, ApiError, type Status } from './api';
import { live } from './liveData';
import { ApplyBar, ConfirmDialog, ReviewDialog, applyState } from './ApplyFlow';
import { Simulator, TraceResult, setSimOpen } from './Simulator';
import { applied, boot, booting, cfg, chooseTheme, theme, confirming, draft, loadConfig, loadError, logout, message, meta, notice, page, pending, pluginPage, plugins, pluginSummary, refreshStatus, reviewOpen, session, setPage, setPlugins, setPluginSummary, setStatus, setStatusError, status, statusError, toast, updateInfo, type Page } from './store';
import { buildNav, flatten, type NavItem, type NavNode } from './nav';
import { anyPluginOn, noSummary, pluginOn, type PluginInfo } from './plugins';
import Plugins from './pages/Plugins';
import PluginPage from './pages/PluginPage';
import { Modal, useLive } from './ui';
import { reminder, servedFrom, waiting, type Volume } from './drives';
import Overview from './pages/Overview';
import Firewall, { newRule, setEditRequest } from './pages/Firewall';
import Networks from './pages/Networks';
import Dns from './pages/Dns';
import Vpn from './pages/Vpn';
import Ids from './pages/Ids';
import Traffic from './pages/Traffic';
import Sharing from './pages/Sharing';
import Drives, { setMountRequest } from './pages/Drives';
import Portal from './pages/Portal';
import System, { exportConfig } from './pages/System';
import Tor from './pages/Tor';
import Os from './pages/Os';
import People from './pages/People';
import QuickRuleDialog from './QuickRule';
// Fonts are bundled so the console never calls out to the internet.
import '@fontsource-variable/dm-sans';
import '@fontsource-variable/manrope';
import './style.css';

const headings: Record<string, { title: string; tagline: string }> = {
  'Overview': { title: 'A clear view of your network.', tagline: 'Understand your connections. Stay in control.' },
  'Firewall': { title: 'Policy, from every angle.', tagline: 'Build, inspect, and test the rules that connect your world.' },
  'Networks': { title: 'Every network, in its place.', tagline: 'Interfaces, VLANs, addressing and DHCP.' },
  'DNS & blocking': { title: 'Names you can trust.', tagline: 'Your own resolver, with ads and trackers filtered out.' },
  'VPN': { title: 'Home, from anywhere.', tagline: 'WireGuard tunnels for your devices and other sites.' },
  'Intrusion detection': { title: 'Eyes on the wire.', tagline: 'Suricata watches traffic for known threats.' },
  'Traffic': { title: 'Who talked to whom.', tagline: 'Every connection through this router: by machine, country, site and company.' },
  'File sharing': { title: 'Folders for the household.', tagline: 'SMB shares served from this router.' },
  'Drives': { title: 'Plug in, unlock, mount.', tagline: 'External drives attached to this router, encrypted or not.' },
  'Guest portal': { title: 'A proper welcome.', tagline: 'Ask guests to accept your terms before they get online.' },
  'System': { title: 'The router itself.', tagline: 'Identity, management access, configuration files and software updates.' },
  'Plugins': { title: 'One capability, one place.', tagline: 'Switch on what this router should do. Each plugin brings its own page.' },
};

/**
 * The core's own pages. Each has a stable name that plugins use to say where
 * their page goes: under one of these, or after one of them.
 */
const core: Array<NavItem & { page: Page; draw: () => JSX.Element }> = [
  { id: 'overview', label: 'Overview', page: 'Overview', section: 'workspace', draw: () => <LayoutDashboard size={18} /> },
  { id: 'firewall', label: 'Firewall', page: 'Firewall', section: 'workspace', draw: () => <Shield size={18} /> },
  { id: 'networks', label: 'Networks', page: 'Networks', section: 'workspace', draw: () => <Network size={18} /> },
  { id: 'dns', label: 'DNS & blocking', page: 'DNS & blocking', section: 'workspace', draw: () => <Globe size={18} /> },
  { id: 'vpn', label: 'VPN', page: 'VPN', section: 'workspace', draw: () => <KeyRound size={18} /> },
  { id: 'ids', label: 'Intrusion detection', page: 'Intrusion detection', section: 'workspace', draw: () => <ShieldAlert size={18} /> },
  { id: 'traffic', label: 'Traffic', page: 'Traffic', section: 'workspace', draw: () => <Activity size={18} /> },
  { id: 'sharing', label: 'File sharing', page: 'File sharing', section: 'workspace', draw: () => <FolderOpen size={18} /> },
  { id: 'drives', label: 'Drives', page: 'Drives', section: 'workspace', draw: () => <HardDrive size={18} /> },
  { id: 'portal', label: 'Guest portal', page: 'Guest portal', section: 'workspace', draw: () => <Wifi size={18} /> },
  { id: 'system', label: 'System', page: 'System', section: 'system', draw: () => <Settings size={18} /> },
  { id: 'plugins', label: 'Plugins', page: 'Plugins', section: 'system', parent: 'system', draw: () => <Blocks size={18} /> },
];

const themeIcons: Record<ThemeChoice, () => JSX.Element> = { system: () => <Monitor size={14} />, light: () => <Sun size={14} />, dark: () => <Moon size={14} /> };

/** Icons a plugin may name in its manifest. Any other name gets the generic one. */
const pluginIcons: Record<string, () => JSX.Element> = {
  'venetian-mask': () => <VenetianMask size={18} />,
  'shield': () => <Shield size={18} />,
  'globe': () => <Globe size={18} />,
  'network': () => <Network size={18} />,
  'folder': () => <FolderOpen size={18} />,
  'drive': () => <HardDrive size={18} />,
  'wifi': () => <Wifi size={18} />,
  'key': () => <KeyRound size={18} />,
  'activity': () => <Activity size={18} />,
  'cpu': () => <Cpu size={18} />,
  'users': () => <Users size={18} />,
};

/** Pages that ship inside the console for plugins that ship with Lignite. Any other plugin gets the plain page. */
const pluginPages: Record<string, () => JSX.Element> = { tor: () => <Tor />, os: () => <Os />, people: () => <People /> };

/** What each plugin asked of the firewall for this draft, in the router's words. */
function PluginRequests() {
  const byPlugin = () => {
    const groups = new Map<string, string[]>();
    for (const r of pluginSummary().firewall) groups.set(r.plugin, [...(groups.get(r.plugin) || []), r.text]);
    return [...groups.entries()];
  };
  const name = (id: string) => plugins().find(p => p.id === id)?.name || id;
  return (
    <Show when={pluginSummary().firewall.length}>
      <section class="surface rule-surface">
        <div class="section-title"><div class="rule-title"><h2>Added by plugins</h2><span class="count-badge">{pluginSummary().firewall.length}</span></div></div>
        <div class="plugin-requests">
          <p class="section-note">Plugins do not write firewall rules. They ask for what they need and the router writes the rules, ahead of your own. These apply as long as the plugin is on.</p>
          <For each={byPlugin()}>{([id, texts]) => <ul class="plain-list"><For each={texts}>{t => <li><b>{name(id)}.</b> {t}</li>}</For></ul>}</For>
        </div>
      </section>
    </Show>
  );
}

function Login() {
  const [password, setPassword] = createSignal(''), [error, setError] = createSignal(''), [busy, setBusy] = createSignal(false);
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    setBusy(true); setError('');
    try { await api.login(password()); setPassword(''); await boot(); }
    catch (err) { setError(err instanceof ApiError && err.status === 401 ? 'That password is not correct.' : message(err)); }
    finally { setBusy(false); }
  }
  return (
    <div class="login-screen">
      <section class="modal login-card" aria-labelledby="login-title">
        <div class="login-brand"><span class="brand-mark">◈</span> <span class="brand-word">lignite</span></div>
        <h2 id="login-title">Sign in to {session()?.hostname || 'your router'}</h2>
        <p>Use the administrator password that was set when Lignite was installed.</p>
        <form onSubmit={submit}>
          <label>Password<input ref={el => queueMicrotask(() => el.focus())} type="password" required autocomplete="current-password" value={password()} onInput={e => setPassword(e.currentTarget.value)} /></label>
          <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
          <div class="modal-actions"><button class="button primary" type="submit" disabled={busy()}>{busy() ? 'Signing in…' : 'Sign in'}</button></div>
        </form>
        <p class="login-foot">Forgotten it? Run <code>lignite passwd</code> on the router’s console.</p>
      </section>
    </div>
  );
}

function Unreachable() {
  return (
    <div class="login-screen">
      <section class="modal login-card" role="alert">
        <div class="login-brand"><span class="brand-mark">◈</span> <span class="brand-word">lignite</span></div>
        <h2>Can’t reach the router</h2>
        <p>{loadError()}</p>
        <div class="modal-actions"><button class="button primary" onClick={boot}><RotateCcw size={14} />Try again</button></div>
      </section>
    </div>
  );
}

function Console() {
  const [help, setHelp] = createSignal(false);
  const rules = () => cfg().rules;
  const routerName = () => cfg().system.hostname || session()?.hostname || 'Lignite router';
  // Plugins switched on in the draft have a page; the navigation is the core's pages plus theirs, where they asked to be.
  const shown = createMemo(() => plugins().filter(p => pluginOn(cfg(), p.id)));
  const nav = createMemo(() => buildNav(core, shown().map(p => ({ id: p.id, label: p.nav.label, section: 'workspace' as const, parent: p.nav.parent, after: p.nav.after, icon: p.nav.icon }))));
  const pageOf = (n: NavNode): Page => (n.plugin ? pluginPage(n.id) : core.find(c => c.id === n.id)!.page);
  const draw = (n: NavNode) => (n.plugin ? (pluginIcons[n.icon || ''] || (() => <Puzzle size={18} />))() : core.find(c => c.id === n.id)!.draw());
  const currentPlugin = createMemo<PluginInfo | undefined>(() => shown().find(p => pluginPage(p.id) === page()));
  const pageLabel = () => currentPlugin()?.nav.label || page();
  const heading = () => (currentPlugin() ? { title: currentPlugin()!.heading.title || currentPlugin()!.name, tagline: currentPlugin()!.heading.tagline || currentPlugin()!.summary } : headings[page()] || headings['Overview']);
  const number = createMemo(() => String(flatten([...nav().workspace, ...nav().system]).findIndex(n => pageOf(n) === page()) + 1).padStart(2, '0'));
  const go = (p: Page) => { setPage(p); window.scrollTo({ top: 0 }); };
  // A plugin that was switched off while its page was open has no page any more.
  createEffect(() => { if (page().startsWith('plugin:') && !currentPlugin()) setPage('Plugins'); });
  // The router tells the console which plugins it has, and again when that changes.
  const [pluginFolder, setPluginFolder] = createSignal('/usr/local/lib/lignite/plugins');
  onCleanup(live.watch('plugins', update => {
    if (update.data === undefined) return;
    const answer = update.data as { plugins: PluginInfo[]; folder: string };
    setPlugins(answer.plugins);
    setPluginFolder(answer.folder);
  }));
  // What plugins change about the draft (IPv6, DNS, the firewall) is worked
  // out by the router, which is the one that can ask them. Asked again a
  // moment after the draft stops changing.
  let asked = 0;
  createEffect(on(() => JSON.stringify(draft()), () => {
    const mine = ++asked;
    if (!draft() || !anyPluginOn(cfg())) { setPluginSummary(noSummary); return; }
    const timer = window.setTimeout(() => {
      api.pluginsResolve(cfg()).then(s => { if (mine === asked) setPluginSummary(s); }).catch(() => { /* the review step checks again */ });
    }, 350);
    onCleanup(() => window.clearTimeout(timer));
  }));
  const item = (n: NavNode, child: boolean) => (
    <button classList={{ active: page() === pageOf(n), 'nav-child': child }} onClick={() => go(pageOf(n))}>
      {draw(n)}{n.label}
      <Show when={n.id === 'firewall' && !n.plugin}><span class="nav-count">{rules().length}</span></Show>
      <Show when={n.id === 'drives' && !n.plugin && waitingDrives().length}><span class="nav-count" title="Attached but not mounted">{waitingDrives().length}</span></Show>
      <Show when={n.id === 'system' && !n.plugin && updateInfo()?.updateAvailable}><span class="nav-count" title={`Lignite ${updateInfo()!.latest} is available`}>UPDATE</span></Show>
    </button>
  );
  const branch = (nodes: NavNode[]) => <For each={nodes}>{n => <>{item(n, false)}<For each={n.children}>{c => item(c, true)}</For></>}</For>;
  // Drives that a restart or unplugging left unmounted are worth a word on every page.
  const drives = useLive('drives');
  const waitingDrives = () => waiting(drives.data()?.volumes || []);
  const served = (v: Volume) => {
    const live = applied() || cfg();
    return servedFrom(v.remembered!.path, live.samba.enabled ? live.samba.shares : [], live.media.enabled ? live.media.folders.map(f => f.path) : []);
  };
  const mountNow = (v: Volume) => { setMountRequest(v.device); go('Drives'); };
  const leave = async (v: Volume) => {
    try { await api.leaveDrive(v.device); } catch (e) { toast(`Could not do that: ${message(e)}`); }
  };
  // The router sends its status as it changes, for as long as the console is open.
  onCleanup(live.watch('status', update => {
    if (update.data !== undefined) setStatus(update.data as Status);
    setStatusError(update.error || '');
  }));

  return (
    <div class="app">
      <aside class="sidebar">
        <a class="brand" href="#" onClick={e => { e.preventDefault(); go('Overview'); }}><span class="brand-mark">◈</span> <span class="brand-word">lignite</span></a>
        <div class="workspace"><div class="device-icon"><Shield size={19} /></div><div><strong>{routerName()}</strong><small><i classList={{ amber: !meta().applied || !!confirming() }} /> {applyState()}</small></div><ChevronRight size={15} /></div>
        <div class="nav-label">WORKSPACE</div>
        <nav>{branch(nav().workspace)}</nav>
        <div class="nav-label system-label">SYSTEM</div>
        <nav>
          {branch(nav().system)}
          <button onClick={exportConfig}><Download size={18} />Export configuration</button>
        </nav>
        <div class="sidebar-bottom">
          <div class="lab-card"><span class="lab-icon"><Terminal size={17} /></span><strong>Your network. In focus.</strong><p>Draft your changes, review them, then apply with a safety net.</p><span class="lab-tag">{session()?.demo ? 'DEMO MODE' : `LIGNITE ${session()?.version || ''}`}</span></div>
          <button class="help-link" onClick={() => setHelp(true)}><CircleHelp size={17} />Quick guide<ArrowUpRight size={15} /></button>
          <div class="profile"><span>AD</span><div><strong>Administrator</strong><small>{session()?.demo ? 'Demo session' : 'Signed in'}</small></div>
            <Show when={!session()?.demo} fallback={<span class="status-dot" />}><button class="icon-button dark profile-out" aria-label="Log out" title="Log out" onClick={logout}><LogOut size={14} /></button></Show>
          </div>
        </div>
      </aside>
      <main>
        <header class="topbar">
          <div>Lignite <ChevronRight size={13} /><strong>{pageLabel()}</strong></div>
          <div class="top-right">
            <Show when={session()?.demo}><span class="demo-pill"><span /> Demo mode</span></Show>
            <Show when={pending()}><span class="demo-pill draft"><span /> Unapplied changes</span></Show>
            <div class="theme-switch" role="radiogroup" aria-label="Colour theme">
              <For each={THEMES}>{choice => <button role="radio" aria-checked={theme() === choice} aria-label={themeName(choice)} title={themeName(choice)} onClick={() => chooseTheme(choice)}>{themeIcons[choice]()}</button>}</For>
            </div>
            <button aria-label="Open guide" onClick={() => setHelp(true)}><CircleHelp size={19} /></button>
            <span class="avatar">AD</span>
          </div>
        </header>
        <div class="content">
          <Show when={statusError()}>
            <div class="banner offline" role="alert"><TriangleAlert size={17} /><div><strong>Lost contact with the router</strong><p>{statusError()} Live figures on this page may be out of date; retrying automatically.</p></div><button class="button" onClick={() => void refreshStatus()}><RotateCcw size={14} />Retry now</button></div>
          </Show>
          <Show when={page() !== 'Drives'}>
            <For each={waitingDrives()}>
              {v => {
                const note = () => reminder(v, served(v));
                return (
                  <div class="banner" role="status"><HardDrive size={17} /><div><strong>{note().title}</strong><p>{note().text}</p></div>
                    <div class="banner-actions"><button class="button" title="Stop reminding me. The folder stays remembered for the next time you mount it." onClick={() => void leave(v)}>Leave it unmounted</button><button class="button primary" onClick={() => mountNow(v)}>{note().action}</button></div>
                  </div>
                );
              }}
            </For>
          </Show>
          <Show when={!meta().applied}>
            <div class="banner" role="status"><EyeOff size={17} /><div><strong>Not yet applied</strong><p>This configuration is saved on the router but has never been activated, so the firewall, DNS, DHCP and other services described here are not running yet. Review it, then apply.</p></div></div>
          </Show>
          <div class="page-heading">
            <div><div class="eyebrow">ROUTER CONSOLE <span>/</span> {number()}</div><h1>{heading().title}</h1><p>{heading().tagline}</p></div>
            <div class="heading-actions">
              <Show when={page() === 'Overview'}>
                <button class="button" onClick={() => go('Networks')}><Settings size={15} /> Configure networks</button>
                <button class="button primary" onClick={() => go('Firewall')}><Shield size={15} /> Manage firewall</button>
              </Show>
              <Show when={page() === 'Firewall'}>
                <button class="button" onClick={() => { go('Overview'); setSimOpen(true); }}><Activity size={15} /> Test a connection</button>
                <button class="button primary" onClick={() => setEditRequest(newRule())}><Plus size={16} /> Create rule</button>
              </Show>
            </div>
          </div>
          <Switch>
            <Match when={page() === 'Overview'}><Overview /></Match>
            <Match when={page() === 'Firewall'}><Firewall /><PluginRequests /></Match>
            <Match when={page() === 'Networks'}><Networks /></Match>
            <Match when={page() === 'DNS & blocking'}><Dns /></Match>
            <Match when={page() === 'VPN'}><Vpn /></Match>
            <Match when={page() === 'Intrusion detection'}><Ids /></Match>
            <Match when={page() === 'Traffic'}><Traffic /></Match>
            <Match when={page() === 'File sharing'}><Sharing /></Match>
            <Match when={page() === 'Drives'}><Drives /></Match>
            <Match when={page() === 'Guest portal'}><Portal /></Match>
            <Match when={page() === 'System'}><System /></Match>
            <Match when={page() === 'Plugins'}><Plugins nav={nav()} folder={pluginFolder()} /></Match>
            <Match when={currentPlugin()}>{p => <Show when={pluginPages[p().id]} fallback={<PluginPage plugin={p()} />}>{pluginPages[p().id]()}</Show>}</Match>
          </Switch>
          <footer><span><span class="footer-mark">◈</span> LIGNITE <span class="footer-divider">/</span> Network clarity, by design.</span><span>{status()?.system.hostname || routerName()} <span class="footer-divider">·</span> v{status()?.system.version || session()?.version || '—'} <span class="footer-divider">·</span> <a href="/LICENSE.txt" target="_blank" rel="noreferrer" title="Lignite is open source, under the Apache License 2.0">Apache 2.0</a> <span class="footer-divider">·</span> <a href="/third-party-notices.txt" target="_blank" rel="noreferrer" title="The software built into Lignite, and its licences">Licences</a></span></footer>
        </div>
      </main>
      <Show when={notice()}><div class="toast" role="status"><Check size={17} />{notice()}</div></Show>
      <ApplyBar />
      <Simulator />
      <TraceResult />
      <QuickRuleDialog />
      <Show when={reviewOpen()}><ReviewDialog /></Show>
      <Show when={confirming()}><ConfirmDialog /></Show>
      <Show when={help()}>
        <Modal title="A little clarity goes a long way." onClose={() => setHelp(false)}>
          <div class="guide">
            <p><b>01 · Explore.</b> The overview shows what the router observes right now: link rates, devices, services and alerts. On the map, areas are your networks, shapes are the devices on them and lines are firewall rules: drag to orbit, and select a network or a device to focus on it.</p>
            <p><b>02 · Draft.</b> Everything you change — rules, networks, DNS, VPN and the rest — is a draft in this browser tab. The router keeps running its current configuration.</p>
            <p><b>03 · Review.</b> Review &amp; apply has the router check your draft. You can preview the exact nftables, dnsmasq and other files it would write.</p>
            <p><b>04 · Apply, then confirm.</b> After applying, confirm within the countdown. If you cannot reach the console any more, the router restores the previous configuration by itself.</p>
            <p class="muted">Shadow warnings and “Preview decision” use a simplified first-match model of zones, protocols and ports. The router’s own validation and the generated ruleset are authoritative.</p>
          </div>
        </Modal>
      </Show>
    </div>
  );
}

function App() {
  onMount(boot);
  return (
    <Switch>
      <Match when={booting() && !draft()}><div class="login-screen"><div class="boot-note"><span class="brand-mark">◈</span> Connecting to the router…</div></div></Match>
      <Match when={loadError() && !draft()}><Unreachable /></Match>
      <Match when={session() && !session()!.authenticated}><Login /></Match>
      <Match when={draft()}><Console /></Match>
      <Match when={true}>
        <div class="login-screen">
          <section class="modal login-card" role="alert">
            <h2>Configuration unavailable</h2>
            <p>The router answered but did not return a configuration.</p>
            <div class="modal-actions"><button class="button primary" onClick={() => loadConfig().catch(() => boot())}><TriangleAlert size={14} />Retry</button></div>
          </section>
        </div>
      </Match>
    </Switch>
  );
}

render(() => <App />, document.getElementById('root')!);
