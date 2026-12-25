// Reading a pasted SSH public key in the console, before it goes anywhere.
// The router checks every key again, more deeply (crates/lignite-core/src/sshkey.rs);
// this is so a mistake is caught while the dialog is still open, and so a
// private key pasted by accident never leaves the browser. Pure, so it can be tested.

const KINDS: Record<string, string> = {
  'ssh-ed25519': 'Ed25519',
  'ssh-rsa': 'RSA',
  'ecdsa-sha2-nistp256': 'ECDSA P-256',
  'ecdsa-sha2-nistp384': 'ECDSA P-384',
  'ecdsa-sha2-nistp521': 'ECDSA P-521',
  'sk-ssh-ed25519@openssh.com': 'Ed25519 security key',
  'sk-ecdsa-sha2-nistp256@openssh.com': 'ECDSA security key',
};

export type Parsed = { ok: true; key: string; kind: string; comment: string } | { ok: false; error: string };

/** Takes a pasted line apart: `key` is what is stored, the key type and the key and nothing else. */
export function parsePublicKey(text: string): Parsed {
  const t = text.trim();
  if (!t) return { ok: false, error: 'Paste the public key: one line starting with ssh-ed25519, ssh-rsa or ecdsa-sha2-….' };
  if (t.includes('PRIVATE KEY')) return { ok: false, error: 'That is a private key. It must never leave your computer: paste the public key instead, the contents of the file ending in .pub.' };
  if (/[\r\n]/.test(t)) return { ok: false, error: 'Paste a single key on one line. For several keys, add them one at a time.' };
  const [kind, blob, ...rest] = t.split(/\s+/);
  if (!(kind in KINDS)) {
    if (kind.includes('-cert-')) return { ok: false, error: 'SSH certificates are not supported; paste the plain public key.' };
    if (kind === 'ssh-dss') return { ok: false, error: 'DSA keys are no longer accepted by SSH servers. Create a new key with ssh-keygen -t ed25519.' };
    return { ok: false, error: 'The line must start with the key type (ssh-ed25519, ssh-rsa or ecdsa-sha2-…), followed by the key. Nothing may come before the key type.' };
  }
  if (!blob || blob.length > 2800 || !/^[A-Za-z0-9+/]+={0,2}$/.test(blob) || blob.length % 4 !== 0) {
    return { ok: false, error: 'The key is damaged or cut short. Copy the whole line from the .pub file again.' };
  }
  return { ok: true, key: `${kind} ${blob}`, kind, comment: rest.join(' ') };
}

/** What a stored key is, in words: "Ed25519", "RSA". */
export function kindLabel(key: string): string {
  return KINDS[key.split(' ')[0]] || key.split(' ')[0];
}

/** A label the router will accept, made from whatever was typed or from the key's own comment. */
export function keyName(typed: string, comment: string): string {
  const clean = (s: string) => s.replace(/[^A-Za-z0-9 \-_.,:/()+]/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 60).trim();
  return clean(typed) || clean(comment.replace('@', ' at ')) || 'SSH key';
}

/** The fingerprint `ssh-keygen -lf` prints, e.g. `SHA256:abc…`, to compare with the one on your computer. */
export async function fingerprint(key: string): Promise<string> {
  const bytes = Uint8Array.from(atob(key.split(' ')[1] || ''), c => c.charCodeAt(0));
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  return `SHA256:${btoa(String.fromCharCode(...digest)).replace(/=+$/, '')}`;
}
