// The console's one live connection to the router, and what travels over it.
import { api } from './api';
import { createLive, type SocketLike } from './live';

type Answer<K extends keyof typeof api> = Awaited<ReturnType<(typeof api)[K]>>;
/** Each live topic is the answer of one of the API's GET requests, under the same name. */
export type LiveData = {
  [K in 'status' | 'history' | 'interfaces' | 'counters' | 'dnsStats' | 'alerts' | 'vpnStatus' | 'portalSessions' | 'accounts' | 's3Status' | 'ddnsStatus' | 'wifiStatus' | 'mediaStatus' | 'shareOwners' | 'devices' | 'plugins' | 'pluginStatus' | 'drives' | 'systemPorts' | 'trafficStatus' | 'services' | 'updateProgress']: Answer<K>;
};
export type LiveTopic = keyof LiveData;

// An ordinary request tells a router that is down from a session that has
// ended: the second answers 401, which brings up the sign-in page.
const lookAtSession = () => void api.status().catch(() => {});

export const live = createLive({
  open: () => new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/live`) as unknown as SocketLike,
  later: (run, ms) => window.setTimeout(run, ms),
  cancel: timer => window.clearTimeout(timer as number),
  onSessionEnded: lookAtSession,
  onLost: lookAtSession,
});

// A tab nobody is looking at asks the router for nothing.
document.addEventListener('visibilitychange', () => (document.hidden ? live.pause() : live.resume()));
if (document.hidden) live.pause();
