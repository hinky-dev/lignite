// Types and a thin fetch wrapper for the Lignite management API (docs/API.md).
import type { Volume } from './drives';
import type { Ports } from './ports';
import type { Summary, TrafficStatus } from './traffic';
import type { Service } from './services';
import type { ShareOwner } from './shares';
import type { AccessPoint, ApState, Radio } from './wifi';

import type { PluginInfo, PluginState, PluginSummary } from './plugins';
export type { PluginInfo, PluginState, PluginSummary } from './plugins';

export type Issue = { severity: 'error' | 'warning'; path: string; message: string };

export type Network = {
  name: string;
  kind: 'wan' | 'lan';
  interface: string;
  vlan: number | null;
  address: string | null;
  gateway: string | null;
  mtu: number | null;
  dhcp: null | { start: string; end: string; leaseHours: number };
  management: boolean;
  ping: boolean;
  /** Takes part in IPv6 when it is switched on. */
  ipv6: boolean;
  /** Upstream networks only: its place among several. The lowest carries the traffic while its link is up. */
  metric?: number | null;
  /** Local networks on a Wi-Fi interface: the Wi-Fi network the router offers there. Its passphrase is stored apart. */
  accessPoint?: AccessPoint;
};

/** The radios of the router, its access points as it runs them, and which ids have a passphrase stored. */
export type WifiStatus = {
  installed: boolean;
  radios: Radio[];
  accessPoints: Array<{ network: string; interface: string; id: string; ssid: string; state: ApState; stations: number | null }>;
  stored: string[];
  country: string | null;
};

export type Host = {
  id: string;
  name: string;
  address: string;
  zone: string;
  mac: string | null;
  position: [number, number, number];
};

export type Rule = {
  id: string;
  name: string;
  source: string;
  destination: string;
  protocol: 'Any' | 'TCP' | 'UDP' | 'ICMP';
  port: string;
  action: 'Allow' | 'Block';
  enabled: boolean;
  sourceHost?: string;
  destinationHost?: string;
  sourceAddress?: string;
  destinationAddress?: string;
  nat?: { publicAddress: string; publicPort: string };
  log?: boolean;
};

/** An SSH public key and the account on the router it logs in to. `key` is the key type and the key, nothing else. */
export type SshKey = { name: string; user: string; key: string };
export type Forwarder = { address: string; tlsName?: string };
export type Blocklist = { name: string; url: string; enabled: boolean };
export type DnsRecord = { name: string; address: string };
export type WgPeer = { name: string; publicKey: string; allowedIps: string[]; endpoint?: string; keepalive?: number };
export type WgTunnel = { name: string; interface: string; address: string; listenPort: number; management: boolean; peers: WgPeer[] };
/** A bucket, or a folder inside one, behind a share. The access key is stored on the router separately and is never part of the configuration. */
export type S3Backing = { bucket: string; prefix: string; region: string; endpoint?: string; cacheGb: number; uploadDelaySecs: number };
/** `path` is a folder on the router; it is unused when `s3` is set. */
/** `asOwner`: read and write files as whoever owns the share's folder, whichever account signed in. */
export type Share = { name: string; path: string; comment: string; readOnly: boolean; guest: boolean; users: string[]; s3?: S3Backing; asOwner?: boolean };
export type S3ShareStatus = {
  share: string; bucket: string; prefix: string; credentials: boolean; keyHint: string | null;
  mounted: boolean; state: string; bufferedBytes: number; waitingUploads: number;
};

export type Config = {
  version: number;
  system: { hostname: string; domain: string; adminPort: number; sshPort: number; sshKeys?: SshKey[];
    /** False: the SSH server accepts keys only. The console is not affected. */
    sshPasswordLogin?: boolean;
    /** Interfaces outside the networks that may still reach SSH and the console, such as a Wi-Fi link. */
    managementInterfaces?: string[] };
  networks: Network[];
  hosts: Host[];
  rules: Rule[];
  firewall: { flowOffload: boolean; logDrops: boolean };
  dns: {
    mode: 'recursive' | 'forward';
    forwarders: Forwarder[];
    intercept: boolean;
    queryLog: boolean;
    blocking: { enabled: boolean; lists: Blocklist[]; allow: string[]; deny: string[] };
    records: DnsRecord[];
  };
  vpn: { wireguard: WgTunnel[] };
  ids: { enabled: boolean; mode: 'ids' | 'ips'; networks: string[]; drop: string[] };
  samba: { enabled: boolean; workgroup: string; networks: string[]; shares: Share[]; discovery: boolean };
  /** Names kept pointed at this router. Passwords and tokens are stored on the router, never here. */
  ddns: { enabled: boolean; entries: Array<{ id: string; provider: 'cloudflare' | 'duckdns' | 'noip' | 'dyndns2'; hostnames: string[]; zone?: string; login?: string; server?: string; ipv6: boolean }> };
  /** A DLNA media server: players on `networks` find it and play what is in `folders`. */
  media: { enabled: boolean; name: string; networks: string[]; folders: Array<{ path: string; kind: 'all' | 'audio' | 'video' | 'pictures' }> };
  portal: { enabled: boolean; networks: string[]; title: string; message: string; sessionMinutes: number; passphrase?: string };
  /** Plugins by id: whether each is switched on, and its own settings, which only the plugin understands. */
  plugins: Record<string, PluginState>;
  /** Off by default: with it on, devices on local networks get public addresses. */
  ipv6: { enabled: boolean; order?: string[] };
  /** `identify`: work out what kind of thing each machine is from what it says about itself. */
  devices?: { identify: boolean };
  /** A history of connections through the router, kept on the router. Off by default. */
  traffic?: { enabled: boolean; networks: string[]; days: number; memoryMb: number };
};

export type PendingConfirm = null | { secondsLeft: number; previousGeneration: number | null };

export type Session = { authenticated: boolean; demo: boolean; version: string; hostname: string };

export type ConfigEnvelope = { config: Config; generation: number | null; applied: boolean; pendingConfirm: PendingConfirm };

export type StatusInterface = {
  zone: string;
  kind: 'wan' | 'lan' | 'vpn';
  ifname: string;
  present: boolean;
  up: boolean;
  speedMbps: number | null;
  mac: string | null;
  addresses: string[];
  /** Public IPv6 addresses; empty when IPv6 is off or nothing has been handed out yet. */
  addresses6: string[];
  rxBytes: number;
  txBytes: number;
  rxBps: number;
  txBps: number;
  /** The metric of the default route through it right now, when there is one. */
  defaultMetric?: number;
};

/** One half minute of the last hour: upstream traffic (average and highest rate), load, and memory in use. */
export type HourPoint = { time: number; rxBps: number; txBps: number; rxPeakBps: number; txPeakBps: number; load1: number; memUsedKb: number; swapUsedKb: number };

/** A machine on a local network: reserved in the configuration, holding a DHCP lease, or simply seen by the router. */
export type Device = {
  mac: string; name: string | null; address: string | null; zone: string | null;
  online: boolean; lastSeen: number | null;
  /** `static`: the machine set its own address. `dhcp` with no `leaseExpires`: its lease has ended. */
  addressing: 'reserved' | 'dhcp' | 'static'; leaseExpires: number | null;
  /** The router remembers it by itself, so it can be forgotten. */
  remembered: boolean;
  /** The vendor of its network card, or "Private address" for an address the device invented. */
  vendor: string | null;
  /** Common web ports found open on it; null until the router has looked. */
  ports: number[] | null;
  portsChecked: number | null;
  /** What kind of thing it is (`phone`, `printer`, …), as far as the router can tell. */
  kind: string | null;
  /** What that rests on: `label` (you said so), `announcement`, `request`, `name` or `vendor`. */
  kindFrom: string | null;
  /** Its model or operating system, when it has said. */
  detail: string | null;
  /** What you said it is. */
  label: string | null;
  /** What it has said about itself, in words. */
  clues: string[];
};
export type Lease = { mac: string; address: string; hostname: string | null; expires: number; zone: string | null };

export type Status = {
  system: { hostname: string; version: string; uptimeSecs: number; load1: number; load5: number; load15: number; memTotalKb: number; memAvailableKb: number; swapTotalKb: number; swapFreeKb: number; cpuCount: number };
  interfaces: StatusInterface[];
  services: Array<{ unit: string; wanted: boolean; active: boolean }>;
  leases: Lease[];
  history: Array<{ time: number; rxBps: number; txBps: number }>;
  apply: { generation: number | null; applied: boolean; pendingConfirm: PendingConfirm };
};

export type Counted = { name: string; count: number };

export type DnsStats = {
  blocking: boolean;
  queryLog: boolean;
  listEntries: number;
  total: number;
  blocked: number;
  topDomains: Counted[];
  topBlocked: Counted[];
  topClients: Counted[];
  recent: Array<{ time: number; client: string; domain: string; blocked: boolean }>;
  lists: Array<{ url: string; entries: number; updated: number | null; error: string | null }>;
};

export type Alert = {
  time: number | string;
  signature: string;
  category: string;
  severity: number;
  source: string;
  destination: string;
  /** The two addresses without their ports, and the port that was connected to. */
  sourceAddress?: string;
  destinationAddress?: string;
  destinationPort?: number;
  protocol: string;
  action: string;
  /** The local network the alert concerns, when one can be named; `A → B` between two of them. */
  network: string | null;
};

/** `enabled` is false for a port no network uses: it is switched off, so its link state is unknown. */
export type PhysicalInterface = { name: string; driver: string | null; mac: string | null; speedMbps: number | null; up: boolean; enabled: boolean;
  /** A Wi-Fi interface: it can be an upstream network, nothing else. */
  wireless?: boolean };

export type VpnStatus = {
  tunnels: Array<{
    name: string;
    interface: string;
    publicKey: string | null;
    listenPort: number;
    peers: Array<{ publicKey: string; endpoint: string | null; latestHandshake: number | null; rxBytes: number; txBytes: number }>;
  }>;
};

export type UpdateInfo = {
  current: string; latest: string | null; updateAvailable: boolean;
  checkedAt: number; error: string | null; previous: string | null; source: string;
};
export type UpdateResult = { ok: boolean; from: string; to: string; log: string[]; restarting: boolean };

/** The Tor plugin's settings. `scope: 'all'` with `routerTraffic: 'tor'` is paranoid mode. */
export type TorSettings = { scope: 'off' | 'networks' | 'all'; networks: string[]; routerTraffic: 'direct' | 'tor'; directNtp: boolean };
export type TorStatus = {
  running: boolean; bootstrap: number; summary: string; circuitEstablished: boolean; version: string | null;
  mode: 'off' | 'networks' | 'router' | 'paranoid' | 'router-traffic'; paranoid: boolean; networks: string[];
};

export type RenderedFile = { path: string; content: string };
export type ApplyResult = { ok: boolean; issues: Issue[]; generation: number | null; confirmSeconds: number; log: string[] };

export class ApiError extends Error {
  status: number;
  issues?: Issue[];
  constructor(status: number, message: string, issues?: Issue[]) {
    super(message);
    this.status = status;
    this.issues = issues;
  }
}

let unauthorized: () => void = () => {};
/** Called whenever the API answers 401, so the app can show the login screen. */
export function onUnauthorized(handler: () => void) {
  unauthorized = handler;
}

async function request<T>(method: 'GET' | 'POST', path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (method !== 'GET') {
    headers['X-Lignite'] = '1';
    headers['Content-Type'] = 'application/json';
  }
  let response: Response;
  try {
    response = await fetch(path, {
      method,
      headers,
      credentials: 'same-origin',
      body: method === 'GET' ? undefined : JSON.stringify(body ?? {}),
    });
  } catch {
    throw new ApiError(0, 'The router did not answer. Check that you can still reach it on this address.');
  }
  let data: any = null;
  try {
    data = await response.json();
  } catch {
    /* empty or non-JSON body */
  }
  if (response.status === 401 && path !== '/api/login') unauthorized();
  if (!response.ok) {
    throw new ApiError(response.status, data?.error || `Request failed (${response.status})`, Array.isArray(data?.issues) ? data.issues : undefined);
  }
  return data as T;
}

const get = <T>(path: string) => request<T>('GET', path);
const post = <T>(path: string, body?: unknown) => request<T>('POST', path, body);

export const api = {
  session: () => get<Session>('/api/session'),
  login: (password: string) => post<{ ok: boolean }>('/api/login', { password }),
  logout: () => post<{ ok: boolean }>('/api/logout'),
  config: () => get<ConfigEnvelope>('/api/config'),
  validate: (config: Config) => post<{ issues: Issue[] }>('/api/validate', { config }),
  preview: (config: Config) => post<{ issues: Issue[]; files: RenderedFile[] }>('/api/preview', { config }),
  apply: (config: Config, confirmSeconds?: number) => post<ApplyResult>('/api/apply', { config, confirmSeconds }),
  confirm: () => post<{ ok: boolean }>('/api/confirm'),
  rollback: () => post<{ ok: boolean; generation: number | null; log: string[] }>('/api/rollback'),
  status: () => get<Status>('/api/status'),
  interfaces: () => get<{ interfaces: PhysicalInterface[] }>('/api/interfaces'),
  counters: () => get<{ rules: Record<string, { packets: number; bytes: number }> }>('/api/firewall/counters'),
  ruleset: () => get<{ text: string }>('/api/firewall/ruleset'),
  dnsStats: () => get<DnsStats>('/api/dns/stats'),
  dnsRefresh: () => post<{ ok: boolean; entries: number; lists: Array<{ url: string; entries: number; error: string | null }> }>('/api/dns/refresh'),
  alerts: () => get<{ alerts: Alert[] }>('/api/ids/alerts'),
  /** The last hour, one point per `stepSecs`. It starts afresh when the service restarts. */
  history: () => get<{ stepSecs: number; points: HourPoint[] }>('/api/history'),
  vpnStatus: () => get<VpnStatus>('/api/vpn/status'),
  keypair: () => post<{ privateKey: string; publicKey: string }>('/api/vpn/keypair'),
  portalSessions: () => get<{ sessions: Array<{ address: string; secondsLeft: number }> }>('/api/portal/sessions'),
  portalRevoke: (address: string) => post<{ ok: boolean }>('/api/portal/revoke', { address }),
  updateInfo: (refresh = false) => get<UpdateInfo>(refresh ? '/api/update?refresh=1' : '/api/update'),
  update: (version?: string) => post<UpdateResult>('/api/update', version ? { version } : {}),
  updateRollback: () => post<UpdateResult>('/api/update/rollback'),
  /** The step a running update is on and how long it has been on it; `step` is null when none is running. */
  updateProgress: () => get<{ step: string | null; seconds: number }>('/api/update/progress'),
  ddnsStatus: () => get<{ installed: boolean; active: boolean; interface: string | null; stored: string[]; hosts: Array<{ host: string; entry: string; ipv4: string | null; ipv6: string | null; result: string | null; updated: number | null }> }>('/api/ddns/status'),
  ddnsSetSecret: (id: string, secret: string) => post<{ ok: boolean; restarted: boolean }>('/api/ddns/secret', { id, secret }),
  ddnsDeleteSecret: (id: string) => post<{ ok: boolean; removed: boolean }>('/api/ddns/secret/delete', { id }),
  ddnsRefresh: () => post<{ ok: boolean }>('/api/ddns/refresh', {}),
  wifiStatus: () => get<WifiStatus>('/api/wifi/status'),
  wifiSetPassphrase: (id: string, passphrase: string) => post<{ ok: boolean; restarted: boolean }>('/api/wifi/passphrase', { id, passphrase }),
  wifiDeletePassphrase: (id: string) => post<{ ok: boolean; removed: boolean }>('/api/wifi/passphrase/delete', { id }),
  drives: () => get<{ volumes: Volume[]; roots: string[] }>('/api/drives'),
  mountDrive: (device: string, destination: string, passphrase?: string, readOnly?: boolean) => post<{ ok: boolean; volume: Volume; restarted?: string[]; problems?: string[] }>('/api/drives/mount', { device, destination, passphrase, readOnly }),
  unmountDrive: (device: string) => post<{ ok: boolean; volume: Volume; stopped?: string[] }>('/api/drives/unmount', { device }),
  /** Restarts the services that serve folders on a mounted drive. */
  restartDriveUsers: (device: string) => post<{ ok: boolean; restarted: string[]; problems: string[] }>('/api/drives/restart-users', { device }),
  leaveDrive: (device: string) => post<{ ok: boolean; volume: Volume }>('/api/drives/leave', { device }),
  startArrays: () => post<{ ok: boolean }>('/api/drives/arrays', {}),
  shareOwners: () => get<{ owners: ShareOwner[] }>('/api/samba/owners'),
  mediaStatus: () => get<{ installed: boolean; active: boolean; folders: Array<{ path: string; state: 'ok' | 'missing' | 'unreadable' | 'unknown' }> }>('/api/media/status'),
  mediaRescan: () => post<{ ok: boolean }>('/api/media/rescan', {}),
  s3Status: () => get<{ shares: S3ShareStatus[] }>('/api/s3/status'),
  s3SetCredentials: (share: string, accessKeyId: string, secretAccessKey: string) => post<{ ok: boolean; mounted: boolean }>('/api/s3/credentials', { share, accessKeyId, secretAccessKey }),
  s3DeleteCredentials: (share: string) => post<{ ok: boolean; removed: boolean }>('/api/s3/credentials/delete', { share }),
  s3Test: (share: Share) => post<{ ok: boolean; message: string }>('/api/s3/test', { share }),
  devices: () => get<{ devices: Device[]; settled: boolean; vendorList: boolean; webPorts: number[]; identify: boolean; kinds: string[] }>('/api/devices'),
  wakeDevice: (mac: string, network?: string) => post<{ ok: boolean; mac: string; networks: string[]; sent: boolean }>('/api/devices/wake', { mac, network }),
  /** Scans one network, or every local network small enough when none is named. */
  scanDevices: (network?: string) => post<{ ok: boolean; networks: string[]; skipped: string[]; asked: number; online: number }>('/api/devices/scan', network ? { network } : {}),
  checkPorts: (mac?: string) => post<{ ok: boolean; checked: number; ports: number[] }>('/api/devices/ports', mac ? { mac } : {}),
  /** Say what a machine is; null has the router work it out again. */
  setDeviceKind: (mac: string, kind: string | null) => post<{ ok: boolean; mac: string; kind: string | null }>('/api/devices/kind', { mac, kind }),
  forgetDevice: (mac: string) => post<{ ok: boolean; forgotten: boolean }>('/api/devices/forget', { mac }),
  plugins: () => get<{ plugins: PluginInfo[]; folder: string }>('/api/plugins'),
  /** What each switched-on plugin observes, by plugin id. */
  pluginStatus: () => get<Record<string, any>>('/api/plugins/status'),
  /** Presses one of a plugin's buttons. `args` is whatever that action takes. */
  pluginAction: (id: string, action: string, args?: unknown) => post<{ ok: boolean }>(`/api/plugins/${encodeURIComponent(id)}/actions/${encodeURIComponent(action)}`, args),
  /** What the plugins change about a draft. */
  pluginsResolve: (config: Config) => post<PluginSummary>('/api/plugins/resolve', { config }),
  /** Accounts on the router a person can log in to: ordinary ones first, root last. */
  accounts: () => get<{ accounts: Array<{ name: string; uid: number }> }>('/api/system/accounts'),
  /** `query` is what `question()` in traffic.ts builds. */
  traffic: (query: string) => get<Summary>(`/api/traffic?${query}`),
  trafficStatus: () => get<TrafficStatus>('/api/traffic/status'),
  trafficClear: () => post<{ ok: boolean }>('/api/traffic/clear', {}),
  trafficTables: () => post<{ ok: boolean }>('/api/traffic/tables', {}),
  services: () => get<{ services: Service[] }>('/api/system/services'),
  restartService: (unit: string) => post<{ ok: boolean; unit: string; done: string }>('/api/system/services/restart', { unit }),
  systemPorts: () => get<{ ports: Ports; panels: string[] }>('/api/system/ports'),
  placeSocket: (id: string, panel: string | null) => post<{ ok: boolean }>('/api/system/ports/place', { id, panel }),
  power: (action: 'reboot' | 'poweroff') => post<{ ok: boolean; action: string; scheduled: boolean }>('/api/system/power', { action }),
};
