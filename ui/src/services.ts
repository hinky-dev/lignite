// The services Lignite runs, for the Services section of the System page and for the Drives page, which
// names the services that serve folders on a drive. The router lists them and restarts them (services.rs);
// this file words what it says. Pure, so it can be tested.

export type ServiceState = 'running' | 'starting' | 'stopped' | 'failed' | 'missing';
export type Service = {
  unit: string; name: string; what: string; state: ServiceState;
  /** When it last started, in seconds since 1970, while it is running. */
  since: number | null;
  /** What restarting it interrupts, when that is worth asking about first. */
  caution: string | null;
  /** `reload` for the firewall, whose rules are loaded again without a pause. */
  action: 'restart' | 'reload';
};
/** A service that serves folders on a drive, and which of its shares or folders those are. */
export type DriveUser = { unit: string; name: string; because: string[] };

/** A state in a word, and whether it is good news. */
export function stateWords(state: ServiceState): { text: string; tone: 'up' | 'down' | 'pending' } {
  switch (state) {
    case 'running': return { text: 'Running', tone: 'up' };
    case 'starting': return { text: 'Starting', tone: 'pending' };
    case 'failed': return { text: 'Failed', tone: 'down' };
    case 'missing': return { text: 'Not installed', tone: 'down' };
    default: return { text: 'Stopped', tone: 'down' };
  }
}

/** How long a service has been running: `40 s`, `12 min`, `5 h`, `3 days`. */
export function runningFor(since: number | null, now: number): string {
  if (since == null) return '—';
  const secs = Math.max(0, Math.floor(now - since));
  if (secs < 120) return `${secs} s`;
  if (secs < 7200) return `${Math.floor(secs / 60)} min`;
  if (secs < 172_800) return `${Math.floor(secs / 3600)} h`;
  return `${Math.floor(secs / 86_400)} days`;
}

/** What the button for a service says, and what it says while it is working. */
export const actionWords = (s: Pick<Service, 'action'>, busy: boolean): string => (s.action === 'reload' ? (busy ? 'Reloading…' : 'Reload') : busy ? 'Restarting…' : 'Restart');

/** The services that are in trouble, for the line above the list. */
export function trouble(services: Service[]): string {
  const bad = services.filter(s => s.state === 'failed' || s.state === 'stopped' || s.state === 'missing');
  if (!bad.length) return '';
  const names = bad.map(s => s.name);
  const list = names.length === 1 ? names[0] : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
  return `${list} ${names.length === 1 ? 'is' : 'are'} not running.`;
}

const joined = (parts: string[]) => (parts.length <= 1 ? parts.join('') : `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`);

/** Who serves folders on a drive, in a sentence: `File sharing (share films) and Media server (folder /mnt/a/films) serve folders on it.` */
export function usersSentence(users: DriveUser[]): string {
  if (!users.length) return '';
  return `${joined(users.map(u => `${u.name} (${u.because.join(', ')})`))} ${users.length === 1 ? 'serves' : 'serve'} folders on it.`;
}

/** What to tell someone after a drive was mounted or unmounted and services were restarted or paused for it. */
export function afterMount(restarted: string[] | undefined): string {
  return restarted?.length ? ` ${joined(restarted)} ${restarted.length === 1 ? 'was' : 'were'} restarted to pick it up.` : '';
}
export function afterUnmount(stopped: string[] | undefined): string {
  return stopped?.length ? ` ${joined(stopped)} had files open on it and ${stopped.length === 1 ? 'was' : 'were'} stopped for a moment to let it go.` : '';
}
