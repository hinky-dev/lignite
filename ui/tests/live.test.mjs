import test from 'node:test';
import assert from 'node:assert/strict';
import { createLive, DOWN } from '../src/live.ts';

/** A stand-in router: sockets that record what they were sent, and timers that run when told to. */
function bench() {
  const sockets = [];
  let timers = [];
  let now = 0;
  const events = { ended: 0, lost: 0 };
  const live = createLive({
    open() {
      const socket = { sent: [], closed: false, onopen: null, onmessage: null, onclose: null, send(text) { this.sent.push(JSON.parse(text)); }, close() { this.closed = true; } };
      sockets.push(socket);
      return socket;
    },
    later(run, ms) { const timer = { run, at: now + ms }; timers.push(timer); return timer; },
    cancel(timer) { timers = timers.filter(t => t !== timer); },
    onSessionEnded: () => { events.ended += 1; },
    onLost: () => { events.lost += 1; },
  });
  return {
    live, sockets, events,
    socket: () => sockets[sockets.length - 1],
    open: () => sockets[sockets.length - 1].onopen(),
    say: message => sockets[sockets.length - 1].onmessage({ data: JSON.stringify(message) }),
    drop: () => sockets[sockets.length - 1].onclose(),
    /** Lets `ms` pass, running the timers that fall due, in order. */
    pass(ms) {
      const until = now + ms;
      for (;;) {
        const due = timers.filter(t => t.at <= until).sort((a, b) => a.at - b.at)[0];
        if (!due) break;
        timers = timers.filter(t => t !== due);
        now = due.at;
        due.run();
      }
      now = until;
    },
  };
}

test('a page says what it shows, and hears each change once', () => {
  const b = bench();
  const heard = [];
  assert.equal(b.sockets.length, 0, 'no connection until a page needs one');
  const stop = b.live.watch('drives', u => heard.push(u));
  assert.equal(b.sockets.length, 1);
  assert.deepEqual(b.socket().sent, [], 'nothing is sent before the connection is open');
  b.open();
  assert.deepEqual(b.socket().sent, [{ watch: ['drives'] }]);

  b.say({ topic: 'drives', data: { volumes: [] } });
  b.say({ topic: 'status', data: { uptime: 1 } });
  b.socket().onmessage({ data: 'not json' });
  assert.deepEqual(heard, [{ data: { volumes: [] } }], 'only what the page watches reaches it');

  // A second watcher of the same topic is told what is known at once, and the router is not asked again.
  const also = [];
  const stopAlso = b.live.watch('drives', u => also.push(u));
  assert.deepEqual(also, [{ data: { volumes: [] } }]);
  assert.deepEqual(b.socket().sent, [{ watch: ['drives'] }]);

  // Another topic changes the list; the list is sent whole, in a fixed order.
  const stopStatus = b.live.watch('status', () => {});
  assert.deepEqual(b.socket().sent[1], { watch: ['drives', 'status'] });
  stopAlso(); stopAlso();
  assert.equal(b.socket().sent.length, 2, 'one watcher of two leaving changes nothing');
  stop();
  assert.deepEqual(b.socket().sent[2], { watch: ['status'] });

  // What was known about a topic nobody watches is not shown as current to the next page.
  const later = [];
  b.live.watch('drives', u => later.push(u));
  assert.deepEqual(later, []);
  assert.deepEqual(b.socket().sent[3], { watch: ['drives', 'status'] });
  stopStatus();
});

test('an error keeps what was last known on screen', () => {
  const b = bench();
  const heard = [];
  b.live.watch('devices', u => heard.push(u));
  b.open();
  b.say({ topic: 'devices', data: { devices: [1] } });
  b.say({ topic: 'devices', error: 'no configuration', status: 500 });
  assert.deepEqual(heard[1], { data: { devices: [1] }, error: 'no configuration' });
  b.say({ topic: 'devices', data: { devices: [1, 2] } });
  assert.deepEqual(heard[2], { data: { devices: [1, 2] } });
});

test('a lost connection is reopened, and pages only hear of it if it stays lost', () => {
  const b = bench();
  const heard = [];
  b.live.watch('status', u => heard.push(u));
  b.open();
  b.say({ topic: 'status', data: 1 });

  b.drop();
  assert.equal(b.events.lost, 1);
  b.pass(999);
  assert.equal(b.sockets.length, 1);
  b.pass(1);
  assert.equal(b.sockets.length, 2, 'a second connection after a second');
  b.open();
  assert.deepEqual(b.socket().sent, [{ watch: ['status'] }], 'which says again what is being shown');
  b.say({ topic: 'status', data: 2 });
  b.pass(10000);
  assert.deepEqual(heard, [{ data: 1 }, { data: 2 }], 'a blip is never mentioned');

  // Gone for longer: say so, keep trying less and less often, and recover.
  b.drop();
  b.pass(1000); b.drop();
  b.pass(2000); b.drop();
  assert.equal(b.sockets.length, 4);
  b.pass(1000);
  assert.deepEqual(heard[2], { data: 2, error: DOWN });
  b.pass(3000);
  assert.equal(b.sockets.length, 5);
  b.drop();
  b.pass(8000); b.drop();
  b.pass(9999);
  assert.equal(b.sockets.length, 6, 'never more often than every ten seconds after that');
  b.pass(1);
  assert.equal(b.sockets.length, 7);
  b.open();
  b.say({ topic: 'status', data: 3 });
  assert.deepEqual(heard[heard.length - 1], { data: 3 });
  assert.equal(heard.filter(u => u.error).length, 1, 'said once, not at every attempt');
  assert.equal(b.events.lost, 6);
});

test('a hidden tab asks for nothing, and a tab with nothing to show hangs up', () => {
  const b = bench();
  const stop = b.live.watch('drives', () => {});
  b.open();
  b.live.pause(); b.live.pause();
  assert.deepEqual(b.socket().sent[1], { watch: [] });
  b.pass(60000);
  assert.equal(b.socket().closed, false, 'the connection is kept for when the tab is looked at again');
  b.live.resume();
  assert.deepEqual(b.socket().sent[2], { watch: ['drives'] });

  // Lost while hidden: not reopened until there is someone to show it to.
  b.live.pause();
  b.drop();
  b.pass(60000);
  assert.equal(b.sockets.length, 1);
  assert.equal(b.events.lost, 0);
  b.live.resume();
  assert.equal(b.sockets.length, 2);
  b.open();

  // The last page stops watching (signing out): the router is told, then the connection closes.
  stop();
  assert.deepEqual(b.socket().sent[b.socket().sent.length - 1], { watch: [] });
  b.pass(2999);
  assert.equal(b.socket().closed, false);
  b.pass(1);
  assert.equal(b.socket().closed, true);
  b.pass(60000);
  assert.equal(b.sockets.length, 2, 'and stays closed');

  // Moving between pages within the linger keeps the connection.
  const again = bench();
  const first = again.live.watch('alerts', () => {});
  again.open();
  first();
  again.pass(1000);
  again.live.watch('devices', () => {});
  again.pass(60000);
  assert.equal(again.sockets.length, 1);
  assert.equal(again.socket().closed, false);
});

test('when the session ends the connection stays closed until someone signs in again', () => {
  const b = bench();
  const stop = b.live.watch('status', () => {});
  b.open();
  b.say({ closed: 'unauthenticated' });
  assert.equal(b.events.ended, 1);
  b.drop();
  b.pass(60000);
  assert.equal(b.sockets.length, 1, 'no reconnecting into a sign-in page');
  assert.equal(b.events.lost, 0);
  stop();
  b.live.watch('status', () => {});
  assert.equal(b.sockets.length, 2, 'the console coming back after signing in opens it again');
});

test('refresh waits for the router’s answer', async () => {
  const b = bench();
  await b.live.refresh('drives');
  const heard = [];
  b.live.watch('drives', u => heard.push(u));
  await b.live.refresh('drives');
  assert.equal(b.socket().sent.length, 0, 'with no open connection there is nobody to ask');
  b.open();

  let done = false;
  const asked = b.live.refresh('drives').then(() => { done = true; });
  assert.deepEqual(b.socket().sent[1], { refresh: ['drives'] });
  b.say({ topic: 'status', data: 1 });
  await Promise.resolve();
  assert.equal(done, false);
  b.say({ topic: 'drives', data: { volumes: ['x'] } });
  await asked;
  assert.deepEqual(heard, [{ data: { volumes: ['x'] } }]);

  // No answer: give up waiting, so a button is not left spinning.
  let gaveUp = false;
  const silent = b.live.refresh('drives').then(() => { gaveUp = true; });
  b.pass(4999);
  await Promise.resolve();
  assert.equal(gaveUp, false);
  b.pass(1);
  await silent;

  // The connection going away also ends the wait.
  const cut = b.live.refresh('drives');
  b.drop();
  await cut;
});
