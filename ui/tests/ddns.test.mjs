import test from 'node:test';
import assert from 'node:assert/strict';
import { entryProblem, hostResult, newId, secretProblem, splitNames } from '../src/ddns.ts';

const entry = (over = {}) => ({ id: 'a', provider: 'duckdns', hostnames: ['myhouse'], ipv6: false, ...over });

test('names typed in one box are split and tidied', () => {
  assert.deepEqual(splitNames(' Home.Example.com, vpn.example.com\nhome.example.com  '), ['home.example.com', 'vpn.example.com']);
  assert.deepEqual(splitNames(''), []);
});

test('each service gets what it needs, and nothing odd', () => {
  assert.equal(entryProblem(entry({ hostnames: ['myhouse', 'cabin.duckdns.org'] }), []), '');
  assert.match(entryProblem(entry({ hostnames: ['my.house'] }), []), /one word/);
  assert.match(entryProblem(entry({ hostnames: [] }), []), /at least one/);
  assert.match(entryProblem(entry(), ['myhouse']), /another account/);

  const cf = over => entry({ provider: 'cloudflare', zone: 'example.com', hostnames: ['home.example.com'], ...over });
  assert.equal(entryProblem(cf(), []), '');
  assert.equal(entryProblem(cf({ hostnames: ['example.com'] }), []), '', 'the domain itself');
  assert.match(entryProblem(cf({ zone: 'example' }), []), /as Cloudflare lists it/);
  assert.match(entryProblem(cf({ hostnames: ['home.example.org'] }), []), /is not in example.com/);
  assert.match(entryProblem(cf({ hostnames: ['notexample.com'] }), []), /is not in example.com/);

  const noip = over => entry({ provider: 'noip', login: 'sam@example.org', hostnames: ['myhouse.ddns.net'], ...over });
  assert.equal(entryProblem(noip(), []), '');
  assert.match(entryProblem(noip({ login: 'sam b' }), []), /account name/);
  assert.match(entryProblem(noip({ hostnames: ['myhouse'] }), []), /full name/);

  const other = over => entry({ provider: 'dyndns2', login: 'sam', server: 'members.dyndns.org', hostnames: ['home.example.net'], ...over });
  assert.equal(entryProblem(other(), []), '');
  assert.equal(entryProblem(other({ server: 'update.example.net:8245' }), []), '');
  for (const server of ['', 'https://members.dyndns.org', 'members.dyndns.org/nic/update', 'members', 'localhost:8245', 'a b.example'])
    assert.match(entryProblem(other({ server }), []), /update server/, server);
  assert.match(entryProblem(other({ hostnames: ['home.example.net\nprotocol=x'] }), []), /full name/);
});

test('a password the updater cannot take is refused before it is sent', () => {
  for (const ok of ['hunter22', 'p#ss,w=rd"x', '0a1b2c3d-0000-4000-8000-123456789abc']) assert.equal(secretProblem(ok), '', ok);
  assert.match(secretProblem(''), /Enter it/);
  for (const bad of ["it's", 'two words', 'back\\slash', 'line\nbreak', 'naïve']) assert.match(secretProblem(bad), /cannot be given/, bad);
  assert.match(secretProblem('x'.repeat(257)), /longer/);
});

test('what the updater last did, in a line', () => {
  const now = 1_800_000_000;
  const good = { host: 'home.example.com', entry: 'a', ipv4: '203.0.113.24', ipv6: null, result: 'good', updated: now - 7300 };
  assert.deepEqual(hostResult(good, true, true, now), { text: '203.0.113.24 · accepted 2 h ago', tone: 'up' });
  assert.equal(hostResult({ ...good, ipv6: '2001:db8::1' }, true, true, now).text, '203.0.113.24 · 2001:db8::1 · accepted 2 h ago');
  assert.deepEqual(hostResult({ ...good, ipv4: null, result: 'badauth', updated: null }, true, true, now), { text: 'Not updated: the service refused the password or token', tone: 'down' });
  assert.equal(hostResult({ ...good, result: 'weird-word' }, true, true, now).text, 'Not updated: weird-word');
  assert.equal(hostResult(undefined, true, true, now).text, 'Nothing published yet');
  assert.equal(hostResult(undefined, true, false, now).text, 'Not running');
  assert.equal(hostResult(good, false, true, now).text, 'Waiting for its password or token');
});

test('a new account gets an id nothing else has', () => {
  const ids = ['ddns-aaaa', 'ddns-bbbb'];
  const sequence = ['aaaa', 'bbbb', 'cccc'];
  assert.equal(newId(ids, () => sequence.shift()), 'ddns-cccc');
  assert.match(newId([]), /^ddns-[a-z0-9]+$/);
});
