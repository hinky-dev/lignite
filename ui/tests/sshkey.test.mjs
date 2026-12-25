import test from 'node:test';
import assert from 'node:assert/strict';
import { fingerprint, keyName, kindLabel, parsePublicKey } from '../src/sshkey.ts';

// A key made for these tests with ssh-keygen; nothing uses it.
const KEY = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILPrIfLL0MPyXc3Ly8WiE3Ny+7kQgur0l1VbQ0RYWRr3';

test('a pasted public key is reduced to its type and the key', () => {
  assert.deepEqual(parsePublicKey(`  ${KEY} me@laptop \n`), { ok: true, key: KEY, kind: 'ssh-ed25519', comment: 'me@laptop' });
  assert.equal(parsePublicKey(`${KEY} work laptop, 2026`).comment, 'work laptop, 2026');
  assert.equal(parsePublicKey(KEY).comment, '');
});

test('anything that is more than a key is refused, with what to do instead', () => {
  const says = (text, needle) => { const r = parsePublicKey(text); assert.equal(r.ok, false, text); assert.ok(r.error.includes(needle), `${text} gave ${r.error}`); };
  says(`command="/bin/sh" ${KEY}`, 'Nothing may come before the key type');
  says(`no-pty ${KEY}`, 'Nothing may come before');
  says(`${KEY}\n${KEY}`, 'single key on one line');
  says('-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA', 'private key');
  says('ssh-ed25519', 'damaged or cut short');
  says('ssh-ed25519 not*base64', 'damaged or cut short');
  says(KEY.slice(0, -3), 'damaged or cut short');
  says('ssh-dss AAAAB3NzaC1kc3MAAACB', 'DSA keys are no longer accepted');
  says('ssh-ed25519-cert-v01@openssh.com AAAA', 'certificates are not supported');
  says('', 'Paste the public key');
});

test('names and labels', () => {
  assert.equal(kindLabel(KEY), 'Ed25519');
  assert.equal(kindLabel('ssh-rsa AAAA'), 'RSA');
  assert.equal(keyName('Work laptop', 'me@laptop'), 'Work laptop');
  assert.equal(keyName('', 'me@laptop'), 'me at laptop', 'falls back to the comment, made safe');
  assert.equal(keyName('  ', ''), 'SSH key');
  assert.equal(keyName('bad"\nname', ''), 'bad name', 'quotes and line breaks never reach the router');
  assert.equal(keyName('x'.repeat(100), '').length, 60);
});

test('the fingerprint matches what ssh-keygen prints', async () => {
  // As printed by `ssh-keygen -lf` for this key.
  assert.equal(await fingerprint(KEY), 'SHA256:kUczlaDcj3PV3CZiCFzjGNB30YlMKXPPAddqu69Xwu0');
  assert.equal(await fingerprint(KEY), await fingerprint(`${KEY}`));
});
