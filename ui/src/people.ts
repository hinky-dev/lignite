// The People plugin's page: who signs in to the file shares, what each one's picture is, and what
// is checked before a name or a password is sent to the router. The pictures are drawn in Face.tsx.
// Pure, so it can be tested.

export type Person = {
  name: string;
  state: 'ok' | 'disabled' | 'no-password';
  /** The picture: a style, or a style and a number (`moods-3`) for another face in it. Absent: one chosen from the name. */
  look?: string | null;
  /** The router made the system account for this person, and removes it with them. */
  made: boolean;
};
export type PeopleStatus = { ready: boolean; problem: string | null; people: Person[]; limits: { passwordMin: number; passwordMax: number }; error?: string };

/** The styles a picture can be in, in the order they are offered. All are in the public domain (CC0 1.0). */
export const LOOKS: Array<{ id: string; name: string }> = [
  { id: 'thumbs', name: 'Thumbs' },
  { id: 'shape-face', name: 'Shapes' },
  { id: 'marbles', name: 'Marbles' },
  { id: 'moods', name: 'Moods' },
  { id: 'cameo', name: 'Cameos' },
  { id: 'initial-face', name: 'Initials' },
  { id: 'gaze', name: 'Gazes' },
  { id: 'rings', name: 'Rings' },
];

const hash = (text: string) => { let h = 2166136261; for (let i = 0; i < text.length; i++) { h ^= text.charCodeAt(i); h = Math.imul(h, 16777619); } return h >>> 0; };

/** The style and the face in it that a look names. A look that is missing or unknown gives a style chosen by the name, always the same one. */
export function parseLook(look: string | null | undefined, name: string): { style: string; variant: number } {
  const text = look || '';
  const exact = LOOKS.find(l => l.id === text);
  if (exact) return { style: exact.id, variant: 0 };
  const numbered = text.match(/^(.+)-(\d{1,4})$/);
  if (numbered && LOOKS.some(l => l.id === numbered[1])) return { style: numbered[1], variant: Number(numbered[2]) };
  return { style: LOOKS[hash(name) % LOOKS.length].id, variant: 0 };
}

/** A look as the router keeps it. */
export const lookText = (style: string, variant: number) => (variant > 0 ? `${style}-${variant}` : style);

/** What the picture is drawn from: the name, so that it is the same everywhere, and the number of the face when another was asked for. */
export const seedFor = (name: string, variant: number) => (variant > 0 ? `${name}#${variant}` : name);

/** The next face in the same style. */
export const another = (look: string | null | undefined, name: string) => { const l = parseLook(look, name); return lookText(l.style, (l.variant + 1) % 10000); };

/** Why a name cannot be used, or an empty string. The router checks again. */
export function nameProblem(name: string, taken: string[]): string {
  if (!name) return 'Give the person a name to sign in with.';
  if (!/^[a-z_][a-z0-9_-]{0,31}$/.test(name)) return 'A name starts with a lowercase letter and goes on with lowercase letters, digits, - or _, up to 32 characters.';
  if (['root', 'nobody', 'daemon', 'admin'].includes(name)) return 'That name belongs to the system. Choose another.';
  if (taken.includes(name)) return `There is already a person named ${name}.`;
  return '';
}

/** Why a password cannot be used, or an empty string. Counted in characters, as the router counts. */
export function passwordProblem(password: string, again: string, limits: { passwordMin: number; passwordMax: number }): string {
  const length = [...password].length;
  if (length < limits.passwordMin) return `The password must be at least ${limits.passwordMin} characters long.`;
  if (length > limits.passwordMax) return `The password can be ${limits.passwordMax} characters at most.`;
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(password)) return 'The password cannot contain line breaks or other control characters.';
  if (password !== again) return 'The two passwords are not the same.';
  return '';
}

export const stateWords = (state: Person['state']): { text: string; tone: 'up' | 'down' | 'pending' } =>
  state === 'ok' ? { text: 'Can sign in', tone: 'up' } : state === 'disabled' ? { text: 'Switched off', tone: 'down' } : { text: 'No password', tone: 'pending' };

type Share = { name: string; guest: boolean; users: string[] };
/** Which shares a person can open: the ones that name them, and the ones open to any account. Shares without a password are everyone's and say nothing about a person. */
export function sharesOf(name: string, shares: Share[]): { named: string[]; open: string[] } {
  const asking = shares.filter(s => !s.guest);
  return { named: asking.filter(s => s.users.includes(name)).map(s => s.name), open: asking.filter(s => !s.users.length).map(s => s.name) };
}

/** That, in a line for the person's card. */
export function sharesLine(name: string, shares: Share[], sharingOn: boolean): string {
  if (!sharingOn) return 'File sharing is off';
  const { named, open } = sharesOf(name, shares);
  const all = [...named, ...open];
  if (!all.length) return 'No share lets them in yet';
  return `Opens ${all.length === 1 ? all[0] : `${all.slice(0, -1).join(', ')} and ${all[all.length - 1]}`}`;
}

/** Names on a share's list that are nobody: a typing slip, or someone who was removed. Groups (`@staff`) are not people and are left alone. */
export const strangers = (users: string[], people: Person[]): string[] => users.filter(u => !u.startsWith('@') && !people.some(p => p.name === u));

/** A share's list of accounts with one name put on it or taken off, as the text of its field. */
export function toggleUser(text: string, name: string): string {
  const users = text.split(/[\s,]+/).filter(Boolean);
  return (users.includes(name) ? users.filter(u => u !== name) : [...users, name]).join(', ');
}
