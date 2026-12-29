// Application state shared by every page: the session, one draft Config, the
// copy the router is running ("applied"), and the last observed Status.
import { createMemo, createRoot, createSignal } from 'solid-js';
import { api, ApiError, onUnauthorized, type Config, type PluginInfo, type PluginSummary, type Session, type Status, type UpdateInfo } from './api';
import { dropFromPlugins, noSummary, renameInPlugins } from './plugins';
import { zonesOf } from './topology';
import { readTheme, THEME_KEY, themeAttribute, type ThemeChoice } from './theme';
import { readScheme, SCHEME_INFO, SCHEME_KEY, schemeAttribute, type Scheme } from './schemes';

/** The page being shown: one of the core's, by name, or a plugin's as `plugin:<id>`. */
export type Page = string;
export const pluginPage = (id: string): Page => `plugin:${id}`;

export const [session, setSession] = createSignal<Session | null>(null);
export const [draft, setDraft] = createSignal<Config | null>(null);
export const [applied, setApplied] = createSignal<Config | null>(null);
/** `generation`: number of the configuration on disk. `applied`: false until one has been activated. */
export const [meta, setMeta] = createSignal<{ generation: number | null; applied: boolean }>({ generation: null, applied: true });
/** Set while the router waits for "Keep changes" after an apply. */
export const [confirming, setConfirming] = createSignal<null | { deadline: number }>(null);
export const [status, setStatus] = createSignal<Status | null>(null);
export const [statusError, setStatusError] = createSignal('');
export const [loadError, setLoadError] = createSignal('');
export const [booting, setBooting] = createSignal(true);
export const [notice, setNotice] = createSignal('');
export const [page, setPage] = createSignal<Page>('Overview');
export const [selectedZone, setSelectedZone] = createSignal<string | null>(null);
/** The machine picked on the network map, by its node id. Like the zone, it stays picked from page to page. */
export const [selectedNode, setSelectedNode] = createSignal<string | null>(null);
export const [reviewOpen, setReviewOpen] = createSignal(false);
/** Every plugin the router knows about. `enabled` there is what the router is running; the draft has its own say. */
export const [plugins, setPlugins] = createSignal<PluginInfo[]>([]);
/** What the plugins change about the draft, as the router last worked it out. */
export const [pluginSummary, setPluginSummary] = createSignal<PluginSummary>(noSummary);
/** What the switched-on plugins say about IPv6 for the draft, with their names. */
export const ipv6Effects = () => {
  const s = pluginSummary();
  const name = (id: string | null | undefined) => (id ? plugins().find(p => p.id === id)?.name || id : null);
  return { ...s.effects, ipv6OffBy: name(s.ipv6OffBy), noIpv6By: Object.fromEntries(Object.entries(s.noIpv6By || {}).map(([zone, id]) => [zone, name(id) || id])) };
};
/** What the router knows about newer Lignite releases. */
export const [updateInfo, setUpdateInfo] = createSignal<UpdateInfo | null>(null);
/** True while an update restarts the daemon; being signed out in that window is expected, not an error. */
export const [updating, setUpdating] = createSignal(false);

function showTheme(choice: ThemeChoice) {
  const pinned = themeAttribute(choice);
  if (pinned) document.documentElement.dataset.theme = pinned;
  else delete document.documentElement.dataset.theme;
}
const storedTheme = () => { try { return localStorage.getItem(THEME_KEY); } catch { return null; } };
/** The colour theme chosen in this browser: follow the system, light or dark. */
export const [theme, setThemeChoice] = createSignal<ThemeChoice>(readTheme(storedTheme()));
showTheme(theme());
export function chooseTheme(choice: ThemeChoice) {
  setThemeChoice(choice);
  try { localStorage.setItem(THEME_KEY, choice); } catch { /* a browser that keeps nothing still gets the theme for this visit */ }
  showTheme(choice);
}

function showScheme(scheme: Scheme) {
  const named = schemeAttribute(scheme);
  if (named) document.documentElement.dataset.scheme = named;
  else delete document.documentElement.dataset.scheme;
  // The colour a phone's browser draws around the page: the sidebar's.
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', SCHEME_INFO[scheme].sidebar);
}
const storedScheme = () => { try { return localStorage.getItem(SCHEME_KEY); } catch { return null; } };
/** The colour scheme chosen in this browser. */
export const [scheme, setSchemeChoice] = createSignal<Scheme>(readScheme(storedScheme()));
showScheme(scheme());
export function chooseScheme(choice: Scheme) {
  setSchemeChoice(choice);
  try { localStorage.setItem(SCHEME_KEY, choice); } catch { /* as for the theme: this visit still gets it */ }
  showScheme(choice);
}

/** The draft configuration. Pages only render once it has loaded. */
export const cfg = () => draft()!;

const derived = createRoot(() => ({
  pending: createMemo(() => !!draft() && JSON.stringify(draft()) !== JSON.stringify(applied())),
  zones: createMemo(() => zonesOf(draft())),
}));
export const pending = derived.pending;
export const zones = derived.zones;
/** There is something to send to the router: edits, or a configuration that was never activated. */
export const canApply = () => !!draft() && (pending() || !meta().applied);

/** Change the draft. Nothing reaches the router until the administrator applies it. */
export function update(change: (config: Config) => void) {
  const next = structuredClone(cfg());
  change(next);
  setDraft(next);
}

export function discard() {
  const current = applied();
  if (current) setDraft(structuredClone(current));
}

let noticeTimer: ReturnType<typeof setTimeout> | undefined;
export function toast(message: string) {
  setNotice(message);
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => setNotice(''), 4500);
}

export const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Fetch the configuration from the router. With `keepDraft`, unsaved edits survive. */
export async function loadConfig(keepDraft = false) {
  const envelope = await api.config();
  const previous = draft();
  setApplied(envelope.config);
  setDraft(keepDraft && previous ? previous : structuredClone(envelope.config));
  setMeta({ generation: envelope.generation, applied: envelope.applied });
  setConfirming(envelope.pendingConfirm ? { deadline: Date.now() + envelope.pendingConfirm.secondsLeft * 1000 } : null);
}

/** Ask the router whether a newer release exists. Failures only show on the System page. */
export async function refreshUpdateInfo(refresh = false) {
  try {
    setUpdateInfo(await api.updateInfo(refresh));
  } catch (error) {
    if (refresh) throw error;
  }
}

/** Ask the router which plugins it has. The navigation is built from the answer. */
export async function refreshPlugins() {
  try {
    setPlugins((await api.plugins()).plugins);
  } catch {
    /* the live connection brings the list as soon as it can */
  }
}

export async function refreshStatus() {
  if (!session()?.authenticated) return;
  try {
    setStatus(await api.status());
    setStatusError('');
  } catch (error) {
    if (!(error instanceof ApiError && error.status === 401)) setStatusError(message(error));
  }
}

/** Load the session and, when signed in, the configuration and first status sample. */
export async function boot() {
  setBooting(true);
  setLoadError('');
  try {
    const current = await api.session();
    setSession(current);
    if (current.authenticated) {
      // After signing in again, edits made before the session expired are kept.
      await loadConfig(!!draft());
      void refreshStatus();
      void refreshUpdateInfo();
      void refreshPlugins();
    }
  } catch (error) {
    setLoadError(message(error));
  } finally {
    setBooting(false);
  }
}

onUnauthorized(() => {
  // The daemon restarts during an update and forgets sessions; the update dialog handles that.
  if (updating()) return;
  const current = session();
  setSession(current ? { ...current, authenticated: false } : { authenticated: false, demo: false, version: '', hostname: '' });
});

export async function logout() {
  try {
    await api.logout();
  } catch {
    /* the session is dropped locally either way */
  }
  const current = session();
  if (current) setSession({ ...current, authenticated: false });
  setDraft(null);
  setApplied(null);
  setStatus(null);
}

/** Rename a zone everywhere it is referenced. */
export function renameZone(config: Config, from: string, to: string) {
  if (from === to) return;
  const swap = (name: string) => (name === from ? to : name);
  config.hosts.forEach(h => { h.zone = swap(h.zone); });
  config.rules.forEach(r => { r.source = swap(r.source); r.destination = swap(r.destination); });
  config.ids.networks = config.ids.networks.map(swap);
  config.samba.networks = config.samba.networks.map(swap);
  config.media.networks = config.media.networks.map(swap);
  config.portal.networks = config.portal.networks.map(swap);
  renameInPlugins(config, plugins(), from, to);
  if (config.ipv6.order) config.ipv6.order = config.ipv6.order.map(swap);
}

/** What still refers to a zone, as human-readable reasons it cannot be removed yet. */
export function zoneReferences(config: Config, zone: string) {
  const reasons: string[] = [];
  const rules = config.rules.filter(r => r.source === zone || r.destination === zone).length;
  const hosts = config.hosts.filter(h => h.zone === zone).length;
  if (rules) reasons.push(`${rules} firewall rule${rules > 1 ? 's' : ''}`);
  if (hosts) reasons.push(`${hosts} host${hosts > 1 ? 's' : ''}`);
  return reasons;
}

export function dropZone(config: Config, zone: string) {
  const keep = (name: string) => name !== zone;
  config.ids.networks = config.ids.networks.filter(keep);
  config.samba.networks = config.samba.networks.filter(keep);
  config.media.networks = config.media.networks.filter(keep);
  config.portal.networks = config.portal.networks.filter(keep);
  dropFromPlugins(config, plugins(), zone);
  if (config.ipv6.order) config.ipv6.order = config.ipv6.order.filter(keep);
}
