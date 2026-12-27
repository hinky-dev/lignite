import { render } from 'solid-js/web';
import { createMemo, createSignal, For, Match, onCleanup, onMount, Show, Switch, type JSX } from 'solid-js';
import { Activity, ArrowUpRight, Check, ChevronRight, CircleHelp, Download, EyeOff, FolderOpen, Globe, HardDrive, KeyRound, LayoutDashboard, LogOut, Network, Plus, RotateCcw, Settings, Shield, ShieldAlert, Terminal, TriangleAlert, VenetianMask, Wifi } from 'lucide-solid';
import { api, ApiError, type Status } from './api';
import { live } from './liveData';
import { ApplyBar, ConfirmDialog, ReviewDialog, applyState } from './ApplyFlow';
import { Simulator, TraceResult, setSimOpen } from './Simulator';
import { applied, boot, booting, cfg, confirming, draft, loadConfig, loadError, logout, message, meta, notice, page, pending, refreshStatus, reviewOpen, session, setPage, setStatus, setStatusError, status, statusError, toast, updateInfo, type Page } from './store';
import { Modal, useLive } from './ui';
import { reminder, servedFrom, waiting, type Volume } from './drives';
import Overview from './pages/Overview';
import Firewall, { newRule, setEditRequest } from './pages/Firewall';
import Networks from './pages/Networks';
import Dns from './pages/Dns';
import Vpn from './pages/Vpn';
import Ids from './pages/Ids';
import Sharing from './pages/Sharing';
import Drives, { setMountRequest } from './pages/Drives';
import Portal from './pages/Portal';
import System, { exportConfig } from './pages/System';
import Tor from './pages/Tor';
// Fonts are bundled so the console never calls out to the internet.
import '@fontsource-variable/dm-sans';
import '@fontsource-variable/manrope';
import './style.css';

const headings: Record<Page, { title: string; tagline: string }> = {
  'Overview': { title: 'A clear view of your network.', tagline: 'Understand your connections. Stay in control.' },
  'Firewall': { title: 'Policy, from every angle.', tagline: 'Build, inspect, and test the rules that connect your world.' },
  'Networks': { title: 'Every network, in its place.', tagline: 'Interfaces, VLANs, addressing and DHCP.' },
  'DNS & blocking': { title: 'Names you can trust.', tagline: 'Your own resolver, with ads and trackers filtered out.' },
  'VPN': { title: 'Home, from anywhere.', tagline: 'WireGuard tunnels for your devices and other sites.' },
  'Intrusion detection': { title: 'Eyes on the wire.', tagline: 'Suricata watches traffic for known threats.' },
  'File sharing': { title: 'Folders for the household.', tagline: 'SMB shares served from this router.' },
  'Drives': { title: 'Plug in, unlock, mount.', tagline: 'External drives attached to this router, encrypted or not.' },
  'Guest portal': { title: 'A proper welcome.', tagline: 'Ask guests to accept your terms before they get online.' },
  'Tor': { title: 'Out of sight.', tagline: 'Send chosen networks, or everything, through the Tor network.' },
  'System': { title: 'The router itself.', tagline: 'Identity, management access, configuration files and software updates.' },
};

const workspaceNav: Array<{ page: Page; icon: () => JSX.Element }> = [
  { page: 'Overview', icon: () => <LayoutDashboard size={18} /> },
  { page: 'Firewall', icon: () => <Shield size={18} /> },
  { page: 'Networks', icon: () => <Network size={18} /> },
  { page: 'DNS & blocking', icon: () => <Globe size={18} /> },
  { page: 'VPN', icon: () => <KeyRound size={18} /> },
  { page: 'Intrusion detection', icon: () => <ShieldAlert size={18} /> },
  { page: 'File sharing', icon: () => <FolderOpen size={18} /> },
  { page: 'Drives', icon: () => <HardDrive size={18} /> },
  { page: 'Guest portal', icon: () => <Wifi size={18} /> },
  { page: 'Tor', icon: () => <VenetianMask size={18} /> },
];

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
        <div class="login-brand"><span class="brand-mark">◈</span> lignite</div>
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
        <div class="login-brand"><span class="brand-mark">◈</span> lignite</div>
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
  const number = createMemo(() => String([...workspaceNav.map(n => n.page), 'System'].indexOf(page()) + 1).padStart(2, '0'));
  const go = (p: Page) => { setPage(p); window.scrollTo({ top: 0 }); };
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
        <a class="brand" href="#" onClick={e => { e.preventDefault(); go('Overview'); }}><span class="brand-mark">◈</span> lignite</a>
        <div class="workspace"><div class="device-icon"><Shield size={19} /></div><div><strong>{routerName()}</strong><small><i classList={{ amber: !meta().applied || !!confirming() }} /> {applyState()}</small></div><ChevronRight size={15} /></div>
        <div class="nav-label">WORKSPACE</div>
        <nav>
          <For each={workspaceNav}>
            {item => <button classList={{ active: page() === item.page }} onClick={() => go(item.page)}>{item.icon()}{item.page}<Show when={item.page === 'Firewall'}><span class="nav-count">{rules().length}</span></Show><Show when={item.page === 'Drives' && waitingDrives().length}><span class="nav-count" title="Attached but not mounted">{waitingDrives().length}</span></Show></button>}
          </For>
        </nav>
        <div class="nav-label system-label">SYSTEM</div>
        <nav>
          <button classList={{ active: page() === 'System' }} onClick={() => go('System')}><Settings size={18} />System<Show when={updateInfo()?.updateAvailable}><span class="nav-count" title={`Lignite ${updateInfo()!.latest} is available`}>UPDATE</span></Show></button>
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
          <div>Lignite <ChevronRight size={13} /><strong>{page()}</strong></div>
          <div class="top-right">
            <Show when={session()?.demo}><span class="demo-pill"><span /> Demo mode</span></Show>
            <Show when={pending()}><span class="demo-pill draft"><span /> Unapplied changes</span></Show>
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
            <div><div class="eyebrow">ROUTER CONSOLE <span>/</span> {number()}</div><h1>{headings[page()].title}</h1><p>{headings[page()].tagline}</p></div>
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
            <Match when={page() === 'Firewall'}><Firewall /></Match>
            <Match when={page() === 'Networks'}><Networks /></Match>
            <Match when={page() === 'DNS & blocking'}><Dns /></Match>
            <Match when={page() === 'VPN'}><Vpn /></Match>
            <Match when={page() === 'Intrusion detection'}><Ids /></Match>
            <Match when={page() === 'File sharing'}><Sharing /></Match>
            <Match when={page() === 'Drives'}><Drives /></Match>
            <Match when={page() === 'Guest portal'}><Portal /></Match>
            <Match when={page() === 'Tor'}><Tor /></Match>
            <Match when={page() === 'System'}><System /></Match>
          </Switch>
          <footer><span><span class="footer-mark">◈</span> LIGNITE <span class="footer-divider">/</span> Network clarity, by design.</span><span>{status()?.system.hostname || routerName()} <span class="footer-divider">·</span> v{status()?.system.version || session()?.version || '—'}</span></footer>
        </div>
      </main>
      <Show when={notice()}><div class="toast" role="status"><Check size={17} />{notice()}</div></Show>
      <ApplyBar />
      <Simulator />
      <TraceResult />
      <Show when={reviewOpen()}><ReviewDialog /></Show>
      <Show when={confirming()}><ConfirmDialog /></Show>
      <Show when={help()}>
        <Modal title="A little clarity goes a long way." onClose={() => setHelp(false)}>
          <div class="guide">
            <p><b>01 · Explore.</b> The overview shows what the router observes right now: link rates, devices, services and alerts. Drag the network to orbit; click a zone to focus on it.</p>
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
