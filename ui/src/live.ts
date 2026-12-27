// The console's live connection: one WebSocket over which the router sends
// each thing a page is showing, once, and again only when it changes.
//
// This file has no imports and touches no browser API directly (the socket
// and the timers are handed in), so the tests can drive it.

export type Update = { data?: unknown; error?: string };
export type Listener = (update: Update) => void;
export type SocketLike = {
  send(text: string): void;
  close(): void;
  onopen: (() => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
};
export type Env = {
  /** Opens a connection to the router. */
  open: () => SocketLike;
  later: (run: () => void, ms: number) => unknown;
  cancel: (timer: unknown) => void;
  /** The router ended the connection because the session is over. */
  onSessionEnded?: () => void;
  /** A connection could not be opened, or was lost. */
  onLost?: () => void;
};

export const DOWN = 'The router is not answering. Trying again…';
/** How long the connection may be gone before pages say so: a reconnect that works at once goes unnoticed. */
const SAY_SO_AFTER = 4000;
/** How long the connection is kept after the last page stopped watching, so moving between pages does not reopen it. */
const LINGER = 3000;
const REFRESH_WAIT = 5000;
const RETRY = [1000, 2000, 4000, 8000, 10000];

export function createLive(env: Env) {
  const listeners = new Map<string, Set<Listener>>();
  const last = new Map<string, Update>();
  const waiting = new Map<string, Array<() => void>>();
  let socket: SocketLike | null = null;
  let isOpen = false;
  let paused = false;
  /** The session ended: stay closed until someone watches afresh. */
  let ended = false;
  let failures = 0;
  let sent = '';
  let retryTimer: unknown = null;
  let lingerTimer: unknown = null;
  let downTimer: unknown = null;
  /** Pages have been told the router has gone quiet, and need not be told again until it has been back. */
  let saidDown = false;

  const wanted = () => (paused ? [] : [...listeners.keys()].sort());
  const stop = (timer: unknown) => { if (timer !== null) env.cancel(timer); return null; };

  function tell(topic: string, update: Update) {
    last.set(topic, update);
    for (const listener of [...(listeners.get(topic) || [])]) listener(update);
    for (const done of waiting.get(topic) || []) done();
    waiting.delete(topic);
  }

  function connect() {
    retryTimer = stop(retryTimer);
    if (socket || ended || !wanted().length) return;
    const mine = env.open();
    socket = mine;
    mine.onopen = () => {
      if (socket !== mine) return;
      isOpen = true; failures = 0; sent = ''; saidDown = false;
      downTimer = stop(downTimer);
      sync();
    };
    mine.onmessage = event => {
      if (socket !== mine || typeof event.data !== 'string') return;
      let message: any;
      try { message = JSON.parse(event.data); } catch { return; }
      if (message?.closed) {
        ended = true;
        env.onSessionEnded?.();
        return;
      }
      if (typeof message?.topic !== 'string' || !listeners.has(message.topic)) return;
      tell(message.topic, typeof message.error === 'string' ? { data: last.get(message.topic)?.data, error: message.error } : { data: message.data });
    };
    mine.onclose = () => {
      if (socket !== mine) return;
      socket = null; isOpen = false; sent = '';
      for (const done of [...waiting.values()].flat()) done();
      waiting.clear();
      if (ended || !wanted().length) return;
      failures += 1;
      env.onLost?.();
      // What pages show is still the last thing the router said; say that it has gone quiet only if it stays gone.
      if (downTimer === null && !saidDown) downTimer = env.later(() => {
        downTimer = null; saidDown = true;
        if (!isOpen) for (const topic of listeners.keys()) tell(topic, { data: last.get(topic)?.data, error: DOWN });
      }, SAY_SO_AFTER);
      retryTimer = env.later(() => { retryTimer = null; connect(); }, RETRY[Math.min(failures, RETRY.length) - 1]);
    };
  }

  /** Brings the connection, and what the router has been asked to send, in line with what pages are showing. */
  function sync() {
    const topics = wanted();
    if (!topics.length && !paused) {
      // Nothing on screen needs the router: hang up, unless a page asks again shortly.
      if (socket && lingerTimer === null) lingerTimer = env.later(() => {
        lingerTimer = null;
        if (!wanted().length && socket) { const closing = socket; socket = null; isOpen = false; sent = ''; closing.close(); }
      }, LINGER);
    } else {
      lingerTimer = stop(lingerTimer);
    }
    if (!socket) return connect();
    if (!isOpen) return;
    const text = JSON.stringify({ watch: topics });
    if (text !== sent) { sent = text; socket.send(text); }
  }

  return {
    /** Starts showing a topic. The listener hears what is already known at once, then every change. Returns how to stop. */
    watch(topic: string, listener: Listener): () => void {
      if (!listeners.size) ended = false;
      let set = listeners.get(topic);
      if (!set) listeners.set(topic, (set = new Set()));
      set.add(listener);
      const known = last.get(topic);
      if (known) listener(known);
      sync();
      return () => {
        const current = listeners.get(topic);
        if (!current?.delete(listener)) return;
        if (!current.size) {
          listeners.delete(topic);
          // What the router said about it stops being kept up to date, so it is not shown to the next page as if it were.
          last.delete(topic);
        }
        sync();
      };
    },
    /** Has the router work a topic out now. Resolves when its answer is in, or straight away when there is no connection to ask on. */
    refresh(topic: string): Promise<void> {
      if (!socket || !isOpen || !listeners.has(topic)) return Promise.resolve();
      const asked = socket;
      return new Promise(resolve => {
        let settled = false;
        const done = () => { if (!settled) { settled = true; env.cancel(timer); resolve(); } };
        const timer = env.later(done, REFRESH_WAIT);
        waiting.set(topic, [...(waiting.get(topic) || []), done]);
        asked.send(JSON.stringify({ refresh: [topic] }));
      });
    },
    /** The tab is hidden: the router need not send anything. */
    pause() { if (!paused) { paused = true; sync(); } },
    resume() { if (paused) { paused = false; sync(); } },
    connected: () => isOpen,
  };
}

export type Live = ReturnType<typeof createLive>;
