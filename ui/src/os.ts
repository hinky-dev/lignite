// How the Operating system page words what its plugin reports. Pure, so it can be tested.

export type OsUpdate = { name: string; from: string | null; to: string };
export type OsStatus = {
  os: { kind: 'debian' | 'raspberry-pi-os' | 'arch' | 'other'; name: string; id: string; version: string | null; codename: string | null; packager: 'apt' | 'pacman' | null; recognised: boolean; note: string | null };
  arch: { machine: string; name: string; family: 'x86' | 'arm' | 'other'; bits: number };
  kernel: string | null;
  hardware: string | null;
  lignite: { version: string; builtFor: string };
  packages: { checked: number | null; updates: OsUpdate[]; installed: number | null; last: { kind: string; time: number; ok: boolean; summary: string } | null };
  /** A look for updates, or their installation, that is under way. */
  job: { kind: string; started: number } | null;
  /** The last lines the package manager printed. */
  log: string[];
  /** Why the router should be restarted, when it should. */
  restart: string | null;
  error?: string;
};

const KINDS: Record<string, string> = { debian: 'Debian', 'raspberry-pi-os': 'Raspberry Pi OS', arch: 'Arch Linux', other: 'Not recognised' };
/** The family a system belongs to, for the chip beside its name. */
export const osFamily = (kind: string): string => KINDS[kind] || 'Not recognised';

const span = (seconds: number): string => {
  if (!Number.isFinite(seconds) || seconds < 90) return 'moments ago';
  if (seconds < 7200) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 172800) return `${Math.floor(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86400)} days ago`;
};

/**
 * Where package updates stand, in one line and one tone: `busy` while a job
 * runs, `problem` when the last one failed, `waiting` when there are updates
 * to install, `fine` when there are none, `unknown` before the first look.
 */
export function updatesHeadline(status: Pick<OsStatus, 'os' | 'packages' | 'job'>, now: number): { text: string; detail: string; tone: 'busy' | 'problem' | 'waiting' | 'fine' | 'unknown' } {
  const { packages, job } = status;
  if (job) return { text: job.kind === 'upgrade' ? 'Installing updates…' : 'Looking for updates…', detail: `Started ${span(now - job.started)}. This page follows along; you can leave it.`, tone: 'busy' };
  if (!status.os.packager) return { text: 'Packages cannot be looked after here', detail: 'This system uses neither apt nor pacman.', tone: 'unknown' };
  const looked = packages.checked ? `Last looked ${span(now - packages.checked)}.` : '';
  if (packages.last && !packages.last.ok) return { text: packages.last.kind === 'upgrade' ? 'The last installation did not finish' : 'The last look for updates did not finish', detail: packages.last.summary, tone: 'problem' };
  if (!packages.checked) return { text: 'Updates have not been looked for yet', detail: 'Check for updates to see what there is.', tone: 'unknown' };
  const n = packages.updates.length;
  if (!n) return { text: 'Everything is up to date', detail: looked, tone: 'fine' };
  return { text: `${n} ${n === 1 ? 'update is' : 'updates are'} waiting`, detail: looked, tone: 'waiting' };
}

/** Whether the install button does anything: there are updates, a package manager, and no job running. */
export const canInstall = (status: Pick<OsStatus, 'os' | 'packages' | 'job'>): boolean => !status.job && !!status.os.packager && status.packages.updates.length > 0;

/** An update in words: a new version of something installed, or something newly brought in. */
export const updateChange = (u: OsUpdate): string => (u.from ? `${u.from} → ${u.to}` : `${u.to} (new)`);
