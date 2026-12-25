// Dynamic DNS: what each service needs, the checks the console makes before an
// account goes into the draft, and how it words what the router reports.
// Pure, so it can be tested. The router checks everything again.

// (Kept free of imports so the tests can load it directly; this mirrors `ago` in devices.ts.)
function ago(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 90) return 'moments ago';
  if (seconds < 7200) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 172800) return `${Math.floor(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86400)} days ago`;
}

export type DdnsProvider = 'cloudflare' | 'duckdns' | 'noip' | 'dyndns2';
export type DdnsEntry = { id: string; provider: DdnsProvider; hostnames: string[]; zone?: string; login?: string; server?: string; ipv6: boolean };

export const providers: Record<DdnsProvider, { label: string; secret: string; secretHelp: string; namesHelp: string; placeholder: string; login: boolean; zone: boolean; server: boolean; ipv6: boolean }> = {
  cloudflare: { label: 'Cloudflare', secret: 'API token', secretHelp: 'An API token for this one domain with the permissions Zone · DNS · Edit and Zone · Zone · Read. Not your global API key.', namesHelp: 'Names in that domain. Each must already exist as a record in Cloudflare.', placeholder: 'home.example.com', login: false, zone: true, server: false, ipv6: true },
  duckdns: { label: 'DuckDNS', secret: 'Token', secretHelp: 'The token shown at the top of your DuckDNS page.', namesHelp: 'Your DuckDNS names, with or without .duckdns.org.', placeholder: 'myhouse', login: false, zone: false, server: false, ipv6: true },
  noip: { label: 'No-IP', secret: 'Password or DDNS key', secretHelp: 'A DDNS key from your No-IP account is safer than your account password.', namesHelp: 'The full names No-IP gave you.', placeholder: 'myhouse.ddns.net', login: true, zone: false, server: false, ipv6: false },
  dyndns2: { label: 'Another service (dyndns2)', secret: 'Password or update key', secretHelp: 'Most dynamic DNS services accept updates the same way, known as dyndns2. Theirs will say which server and account name to use.', namesHelp: 'The full names to keep up to date.', placeholder: 'home.example.net', login: true, zone: false, server: true, ipv6: true },
};

const label = (s: string) => /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(s);
const domain = (s: string) => s.length <= 253 && s.includes('.') && s.split('.').every(label);

/** Names as typed in one box: separated by commas, spaces or new lines; lower case. */
export function splitNames(text: string): string[] {
  return [...new Set(text.toLowerCase().split(/[\s,]+/).filter(Boolean))];
}

/** Whether a password or token can be stored: the updater takes no space, quote or backslash. */
export function secretProblem(secret: string): string {
  if (!secret) return 'Enter it.';
  if (secret.length > 256) return 'That is longer than 256 characters.';
  if (!/^[\x21-\x7e]+$/.test(secret) || /['\\]/.test(secret)) return 'It contains a space, a quote (\') or a backslash, which the updater cannot be given. Use a token or update key from the service instead of an account password.';
  return '';
}

/** Why an account cannot go into the draft, or '' when it can. `others` are names other accounts already hold. */
export function entryProblem(e: DdnsEntry, others: string[]): string {
  const p = providers[e.provider];
  const zone = (e.zone || '').toLowerCase();
  if (p.zone && !domain(zone)) return 'Give the domain the names are in, as Cloudflare lists it: example.com.';
  if (p.server && !/^[a-z0-9.-]+(:\d{1,5})?$/i.test(e.server || '')) return 'Give the service’s update server, such as members.dyndns.org, without https:// or a path.';
  if (p.server && !domain((e.server || '').split(':')[0].toLowerCase()) && (e.server || '').split(':')[0] !== 'localhost') return 'Give the service’s update server, such as members.dyndns.org, without https:// or a path.';
  if (p.login && !/^[A-Za-z0-9@._+-]{1,128}$/.test(e.login || '')) return 'Give the account name or e-mail address you sign in to the service with.';
  if (!e.hostnames.length) return 'Give at least one name.';
  if (e.hostnames.length > 16) return 'At most 16 names for one account.';
  for (const name of e.hostnames) {
    if (e.provider === 'duckdns') {
      if (!label(name.replace(/\.duckdns\.org$/, ''))) return `${name}: a DuckDNS name is one word, such as myhouse or myhouse.duckdns.org.`;
    } else if (!domain(name)) return `${name}: give the full name, such as ${p.placeholder}.`;
    else if (p.zone && name !== zone && !name.endsWith(`.${zone}`)) return `${name} is not in ${zone}.`;
    if (others.includes(name)) return `${name} is already kept up to date by another account.`;
  }
  return '';
}

export type HostStatus = { host: string; entry: string; ipv4: string | null; ipv6: string | null; result: string | null; updated: number | null };

/** What the updater last did for a name, in a line. */
export function hostResult(h: HostStatus | undefined, stored: boolean, running: boolean, now: number): { text: string; tone: 'up' | 'down' | 'pending' } {
  if (!stored) return { text: 'Waiting for its password or token', tone: 'down' };
  if (!h || (!h.result && !h.ipv4 && !h.ipv6)) return { text: running ? 'Nothing published yet' : 'Not running', tone: 'pending' };
  if (h.result && h.result !== 'good' && h.result !== 'nochg') {
    const why: Record<string, string> = { badauth: 'the service refused the password or token', nohost: 'the service does not know this name', noconnect: 'the service could not be reached', failed: 'the update failed', abuse: 'the service has blocked this name for too many updates', notfqdn: 'the service says the name is incomplete' };
    return { text: `Not updated: ${why[h.result] || h.result}`, tone: 'down' };
  }
  const address = [h.ipv4, h.ipv6].filter(Boolean).join(' · ');
  return { text: `${address || 'Up to date'}${h.updated ? ` · accepted ${ago(now - h.updated)}` : ''}`, tone: 'up' };
}

/** An id for a new account: it only ever names the stored secret. */
export function newId(existing: string[], random: () => string = () => Math.random().toString(36).slice(2, 10)): string {
  for (;;) {
    const id = `ddns-${random()}`;
    if (!existing.includes(id)) return id;
  }
}
