import test from 'node:test';
import assert from 'node:assert/strict';
import { ownerBlocked, ownerNote } from '../src/shares.ts';

const owner = extra => ({ share: 'backups', state: 'acting', user: 'ekeyser', group: 'lignite-g964', present: true, ...extra });

test('a share says who it acts as', () => {
  assert.deepEqual(ownerNote(true, owner({})), { text: 'Files as ekeyser, group number 964', tone: 'up' });
  assert.deepEqual(ownerNote(true, owner({ user: 'lignite-u1000', group: 'staff' })), { text: 'Files as number 1000, group staff', tone: 'up' });
  assert.deepEqual(ownerNote(true, owner({ group: null })), { text: 'Files as ekeyser', tone: 'up' });
  // A name that only looks like one the router made is left as it is.
  assert.equal(ownerNote(true, owner({ user: 'lignite-user', group: null })).text, 'Files as lignite-user');
  assert.equal(ownerNote(true, owner({ user: 'lignite-g5', group: null })).text, 'Files as lignite-g5');
});

test('and says so when it cannot, or does not yet', () => {
  assert.deepEqual(ownerNote(false, undefined), { text: 'Will act as the folder’s owner once applied', tone: 'pending' });
  assert.deepEqual(ownerNote(false, owner({})), { text: 'Will act as the folder’s owner once applied', tone: 'pending' });
  assert.equal(ownerNote(true, undefined).tone, 'pending');
  const away = ownerNote(true, owner({ present: false }));
  assert.match(away.text, /^Files as ekeyser, group number 964 \(as last seen; the folder is not there now\)$/);
  assert.equal(away.tone, 'pending');
  assert.match(ownerNote(true, owner({ state: 'unknown', user: null, group: null, present: false })).text, /not known yet\. Mount the drive/);
  assert.deepEqual([ownerNote(true, owner({ state: 'root', user: null, group: null })).tone, ownerNote(true, owner({ state: 'failed', user: null, group: null })).tone], ['down', 'down']);
  assert.match(ownerNote(true, owner({ state: 'root', user: null })).text, /belongs to root/);
});

test('acting as the owner needs a sign-in and a folder', () => {
  assert.equal(ownerBlocked({ guest: false }), '');
  assert.match(ownerBlocked({ guest: true }), /without a password/);
  assert.match(ownerBlocked({ guest: false, s3: { bucket: 'b' } }), /S3/);
  assert.match(ownerBlocked({ guest: true, s3: { bucket: 'b' } }), /S3/);
});
