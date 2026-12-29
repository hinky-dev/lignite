// Topology helpers: which zones exist, and how a connection drawn on the map
// becomes a firewall rule. Where things sit on the map is in map.ts. Zones come from the router configuration
// (every network plus every VPN tunnel), so nothing here assumes a fixed set.
import type { Config, Host, Rule } from './api';
export type { Host } from './api';

export type Position = [number, number, number];
export type ZoneKind = 'wan' | 'lan' | 'vpn';
export type ZoneInfo = { name: string; kind: ZoneKind };
/** Sample hosts used by the test suite. */
export const starterHosts: Host[] = [
  { id: 'remote-admin', name: 'Remote administrator', address: '198.51.100.10', zone: 'WAN', mac: null, position: [-6, 0.4, -1.3] },
  { id: 'app-server', name: 'Application server', address: '192.168.10.20', zone: 'LAN', mac: null, position: [4, 0.4, -2.4] },
  { id: 'workstation', name: 'Workstation', address: '192.168.10.30', zone: 'LAN', mac: null, position: [6, 0.4, -3] },
];

// Sand, cream and a lightened wine from the console's own colours, with cooler ones between them so that
// neighbours can be told apart. They are light because the map they are drawn on is dark in either theme.
const palette = ['#dcab6b', '#7fc4e8', '#c4506a', '#ffffb3', '#b89ad6', '#6fb3a8'];
export function zoneColor(index: number) {
  return palette[((index % palette.length) + palette.length) % palette.length];
}

export function zonesOf(config: Config | null | undefined): ZoneInfo[] {
  if (!config) return [];
  return [
    ...config.networks.map(n => ({ name: n.name, kind: n.kind as ZoneKind })),
    ...config.vpn.wireguard.map(t => ({ name: t.name, kind: 'vpn' as ZoneKind })),
  ];
}

export function validIPv4(value: string) {
  return /^(\d{1,3}\.){3}\d{1,3}$/.test(value) && value.split('.').every(p => Number(p) <= 255 && (p === '0' || !p.startsWith('0')));
}

export function validCidr(value: string) {
  const [address, prefix, ...rest] = value.split('/');
  return rest.length === 0 && validIPv4(address || '') && /^\d{1,2}$/.test(prefix || '') && Number(prefix) <= 32;
}

export function validPort(value: string) {
  return /^\d+$/.test(value) && Number(value) >= 1 && Number(value) <= 65535;
}

/** `Any`, a single port, or an ascending range such as `8000-8100`. */
export function validPortSpec(value: string) {
  if (value === 'Any') return true;
  const parts = value.split('-');
  if (parts.length === 1) return validPort(parts[0]);
  return parts.length === 2 && validPort(parts[0]) && validPort(parts[1]) && Number(parts[0]) < Number(parts[1]);
}

export function validMac(value: string) {
  return /^([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}$/.test(value);
}

/** What an endpoint id names: a configured host by its id, or `zone:<name>` for a whole network (`zone:Any` for all of them). */
export function endpoint(id: string, hosts: Host[], zones: string[]) {
  const h = hosts.find(h => h.id === id);
  if (h) return { zone: h.zone, address: h.address as string | undefined, host: h.id as string | undefined, name: h.name };
  const z = id.replace('zone:', '');
  if (!id.startsWith('zone:') || (z !== 'Any' && !zones.includes(z))) throw new Error('Unknown endpoint');
  return { zone: z, address: undefined, host: undefined, name: z === 'Any' ? 'Any network' : `${z} network` };
}

export function ruleFromConnection(source: string, destination: string, hosts: Host[], zones: string[]): Rule {
  const a = endpoint(source, hosts, zones), b = endpoint(destination, hosts, zones);
  return {
    id: crypto.randomUUID(), name: `${a.name} → ${b.name}`, source: a.zone, destination: b.zone,
    sourceHost: a.host, destinationHost: b.host, sourceAddress: a.address, destinationAddress: b.address,
    protocol: 'TCP', port: '443', action: 'Allow', enabled: true, log: false,
  };
}

/** Pointer-based dragging also works where native HTML drag-and-drop is unavailable. */
export function dragPointer(e: PointerEvent, drop: (x: number, y: number) => void, click: () => void) {
  if (e.button !== 0) return;
  e.preventDefault();
  const target = e.currentTarget as HTMLElement;
  const start = [e.clientX, e.clientY];
  target.setPointerCapture(e.pointerId);
  let ghost: HTMLDivElement | undefined;
  function move(event: PointerEvent) {
    if (Math.hypot(event.clientX - start[0], event.clientY - start[1]) < 6) return;
    if (!ghost) {
      ghost = document.createElement('div');
      ghost.className = 'drag-rule-ghost';
      ghost.textContent = '＋ New rule';
      document.body.appendChild(ghost);
    }
    document.querySelectorAll('.rule-drop-target').forEach(n => n.classList.remove('rule-drop-target'));
    const hit = document.elementFromPoint(event.clientX, event.clientY)?.closest('[data-endpoint]');
    hit?.classList.add('rule-drop-target');
    ghost.style.left = `${event.clientX}px`;
    ghost.style.top = `${event.clientY}px`;
    const canvas = document.querySelector('.network-map.accepts-drops');
    const rect = canvas?.getBoundingClientRect();
    canvas?.classList.toggle('drop-active', !!rect && event.clientX >= rect.left && event.clientX <= rect.right && event.clientY >= rect.top && event.clientY <= rect.bottom);
  }
  function clean() {
    target.removeEventListener('pointerup', finish);
    target.removeEventListener('pointercancel', clean);
    target.removeEventListener('pointermove', move);
    ghost?.remove();
    document.querySelectorAll('.rule-drop-target').forEach(n => n.classList.remove('rule-drop-target'));
    document.querySelector('.network-map.accepts-drops')?.classList.remove('drop-active');
    if (target.hasPointerCapture(e.pointerId)) target.releasePointerCapture(e.pointerId);
  }
  function finish(event: PointerEvent) {
    clean();
    if (Math.hypot(event.clientX - start[0], event.clientY - start[1]) > 6) drop(event.clientX, event.clientY);
    else click();
  }
  target.addEventListener('pointerup', finish);
  target.addEventListener('pointercancel', clean);
  target.addEventListener('pointermove', move);
}
