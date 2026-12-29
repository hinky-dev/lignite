import test from 'node:test';
import assert from 'node:assert/strict';
import { actionWords, afterMount, afterUnmount, runningFor, stateWords, trouble, usersSentence } from '../src/services.ts';

const service = (name, state, extra = {}) => ({ unit: `${name}.service`, name, what: '', state, since: null, caution: null, action: 'restart', ...extra });

test('a state is said in a word, and a running time in the largest unit that fits', () => {
  assert.deepEqual(['running', 'starting', 'stopped', 'failed', 'missing'].map(s => stateWords(s)), [{ text: 'Running', tone: 'up' }, { text: 'Starting', tone: 'pending' }, { text: 'Stopped', tone: 'down' }, { text: 'Failed', tone: 'down' }, { text: 'Not installed', tone: 'down' }]);
  assert.deepEqual([0, 40, 119, 120, 7199, 7200, 172_799, 172_800, 9 * 86_400].map(s => runningFor(1000, 1000 + s)), ['0 s', '40 s', '119 s', '2 min', '119 min', '2 h', '47 h', '2 days', '9 days']);
  assert.equal(runningFor(null, 5000), '—');
  assert.equal(runningFor(1000, 900), '0 s', 'a clock that is a little behind does not show a negative time');
  assert.deepEqual([actionWords({ action: 'restart' }, false), actionWords({ action: 'restart' }, true), actionWords({ action: 'reload' }, false), actionWords({ action: 'reload' }, true)], ['Restart', 'Restarting…', 'Reload', 'Reloading…']);
});

test('services in trouble are named above the list', () => {
  assert.equal(trouble([service('DNS and DHCP', 'running'), service('Resolver', 'starting')]), '');
  assert.equal(trouble([service('DNS and DHCP', 'running'), service('Media server', 'failed')]), 'Media server is not running.');
  assert.equal(trouble([service('File sharing', 'stopped'), service('Media server', 'failed'), service('Tor', 'missing')]), 'File sharing, Media server and Tor are not running.');
});

test('the services that serve folders on a drive are named in a sentence', () => {
  assert.equal(usersSentence([]), '');
  assert.equal(usersSentence([{ unit: 'smbd.service', name: 'File sharing', because: ['share films', 'share docs'] }]), 'File sharing (share films, share docs) serves folders on it.');
  assert.equal(usersSentence([{ unit: 'smbd.service', name: 'File sharing', because: ['share films'] }, { unit: 'minidlna.service', name: 'Media server', because: ['folder /mnt/archive/films'] }]), 'File sharing (share films) and Media server (folder /mnt/archive/films) serve folders on it.');
  assert.deepEqual([afterMount(undefined), afterMount([]), afterMount(['File sharing']), afterMount(['File sharing', 'Media server'])], ['', '', ' File sharing was restarted to pick it up.', ' File sharing and Media server were restarted to pick it up.']);
  assert.deepEqual([afterUnmount([]), afterUnmount(['Media server']), afterUnmount(['File sharing', 'Media server'])], ['', ' Media server had files open on it and was stopped for a moment to let it go.', ' File sharing and Media server had files open on it and were stopped for a moment to let it go.']);
});
