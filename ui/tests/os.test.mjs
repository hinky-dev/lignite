import test from 'node:test';
import assert from 'node:assert/strict';
import { canInstall, osFamily, updateChange, updatesHeadline } from '../src/os.ts';

const now = 1_800_000_000;
const status = (more = {}) => ({ os: { packager: 'apt' }, packages: { checked: now - 1800, updates: [], installed: 600, last: { kind: 'check', time: now - 1800, ok: true, summary: 'Everything is up to date.' } }, job: null, ...more });
const two = [{ name: 'openssl', from: '3.5.1-1', to: '3.5.1-1+deb13u1' }, { name: 'linux-image-6.12.41', from: null, to: '6.12.41-1' }];

test('where package updates stand is said in one line', () => {
  assert.deepEqual(updatesHeadline(status(), now), { text: 'Everything is up to date', detail: 'Last looked 30 min ago.', tone: 'fine' });
  const waiting = status({ packages: { ...status().packages, updates: two } });
  assert.deepEqual([updatesHeadline(waiting, now).text, updatesHeadline(waiting, now).tone], ['2 updates are waiting', 'waiting']);
  assert.equal(updatesHeadline(status({ packages: { ...status().packages, updates: two.slice(0, 1) } }), now).text, '1 update is waiting');
  assert.deepEqual([updatesHeadline(status({ packages: { checked: null, updates: [], installed: null, last: null } }), now).tone], ['unknown']);
  // A job under way comes before everything else, and says which.
  const installing = updatesHeadline(status({ job: { kind: 'upgrade', started: now - 200 } }), now);
  assert.deepEqual([installing.text, installing.tone], ['Installing updates…', 'busy']);
  assert.ok(installing.detail.startsWith('Started 3 min ago'));
  assert.equal(updatesHeadline(status({ job: { kind: 'check', started: now } }), now).text, 'Looking for updates…');
  // A failure is said in the package manager's own summary, not hidden behind an old count.
  const failed = updatesHeadline(status({ packages: { checked: now - 9000, updates: two, installed: 600, last: { kind: 'upgrade', time: now - 60, ok: false, summary: 'The package manager reported a failure.' } } }), now);
  assert.deepEqual(failed, { text: 'The last installation did not finish', detail: 'The package manager reported a failure.', tone: 'problem' });
  assert.equal(updatesHeadline(status({ os: { packager: null } }), now).tone, 'unknown');
});

test('installing is only offered when it would do something', () => {
  const waiting = status({ packages: { ...status().packages, updates: two } });
  assert.equal(canInstall(waiting), true);
  assert.equal(canInstall(status()), false, 'nothing to install');
  assert.equal(canInstall({ ...waiting, job: { kind: 'check', started: now } }), false, 'a job is running');
  assert.equal(canInstall({ ...waiting, os: { packager: null } }), false, 'no package manager Lignite can drive');
});

test('systems and updates are named plainly', () => {
  assert.deepEqual(['debian', 'raspberry-pi-os', 'arch', 'other', 'plan9'].map(osFamily), ['Debian', 'Raspberry Pi OS', 'Arch Linux', 'Not recognised', 'Not recognised']);
  assert.equal(updateChange(two[0]), '3.5.1-1 → 3.5.1-1+deb13u1');
  assert.equal(updateChange(two[1]), '6.12.41-1 (new)');
});
