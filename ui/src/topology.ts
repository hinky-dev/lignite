// Topology helpers: where zones and hosts sit on the canvas, and how a drawn
// connection becomes a firewall rule. Zones come from the router configuration
// (every network plus every VPN tunnel), so nothing here assumes a fixed set.
import type { Config, Host, Rule } from './api';
export type { Host } from './api';

export type Position = [number, number, number];
export type ZoneKind = 'wan' | 'lan' | 'vpn';
export type ZoneInfo = { name: string; kind: ZoneKind };
/** Region centre for every zone name, plus `Any`. */
export type Layout = Record<string, Position>;

/** Sample hosts used by the test suite. */
export const starterHosts: Host[] = [
  { id: 'remote-admin', name: 'Remote administrator', address: '198.51.100.10', zone: 'WAN', mac: null, position: [-6, 0.4, -1.3] },
  { id: 'app-server', name: 'Application server', address: '192.168.10.20', zone: 'LAN', mac: null, position: [4, 0.4, -2.4] },
  { id: 'workstation', name: 'Workstation', address: '192.168.10.30', zone: 'LAN', mac: null, position: [6, 0.4, -3] },
];

const palette = ['#dca371', '#9bc0a1', '#aa96c2', '#7ba9ba', '#c9b97a', '#c48f9d'];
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

/** Regions are 8 × 6 cells. The first four keep the original 2 × 2 arrangement; later ones extend sideways. */
export function zoneCell(index: number): Position {
  const base: Array<[number, number]> = [[-5, -4], [5, -4], [-5, 4], [5, 4]];
  if (index < 4) return [base[index][0], 0, base[index][1]];
  const k = index - 4;
  const column = Math.floor(k / 2);
  const side = column % 2 === 0 ? 1 : -1;
  const step = Math.floor(column / 2) + 1;
  return [side * (5 + 10 * step), 0, k % 2 === 0 ? -4 : 4];
}

export function zoneLayout(zones: string[]): Layout {
  const layout: Layout = { Any: [0, 0, 0] };
  zones.forEach((zone, index) => { layout[zone] = zoneCell(index); });
  return layout;
}

/** Half-width of the area covered by regions, for clamping drops and framing the camera. */
export function layoutExtent(layout: Layout) {
  return Math.max(9, ...Object.entries(layout).filter(([z]) => z !== 'Any').map(([, p]) => Math.abs(p[0]) + 4));
}

/** Horizontal centre and half-width of the regions, so the camera can frame an uneven layout. */
export function layoutFrame(layout: Layout): { center: number; half: number } {
  const xs = Object.entries(layout).filter(([z]) => z !== 'Any').map(([, p]) => p[0]);
  if (!xs.length) return { center: 0, half: 9 };
  const min = Math.min(...xs), max = Math.max(...xs);
  return { center: (min + max) / 2, half: Math.max(9, (max - min) / 2 + 4) };
}

export function regionAt(p: number[], layout: Layout): string | undefined {
  return Object.keys(layout).find(z => z !== 'Any' && Math.abs(p[0] - layout[z][0]) <= 4 && Math.abs(p[2] - layout[z][2]) <= 3);
}

export function positionInRegion(zone: string, index = 0, layout: Layout): Position {
  const c = layout[zone] || layout.Any;
  return [c[0] - 2 + (index % 3) * 2, 0.4, c[2] - 1 + (Math.floor(index / 3) % 3) * 1.5];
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

export function endpoint(id: string, hosts: Host[], layout: Layout) {
  const h = hosts.find(h => h.id === id);
  if (h) return { zone: h.zone, address: h.address as string | undefined, host: h.id as string | undefined, name: h.name, position: h.position };
  const z = id.replace('zone:', '');
  if (!id.startsWith('zone:') || !(z in layout)) throw new Error('Unknown endpoint');
  return { zone: z, address: undefined, host: undefined, name: z === 'Any' ? 'Any network' : `${z} network`, position: layout[z] };
}

export function ruleFromConnection(source: string, destination: string, hosts: Host[], layout: Layout): Rule {
  const a = endpoint(source, hosts, layout), b = endpoint(destination, hosts, layout);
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
      ghost.textContent = target.closest('.studio-tools') ? '＋ New rule' : 'Move node';
      document.body.appendChild(ghost);
    }
    document.querySelectorAll('.rule-drop-target').forEach(n => n.classList.remove('rule-drop-target'));
    if (target.closest('.studio-tools')) {
      const hit = document.elementFromPoint(event.clientX, event.clientY)?.closest('[data-endpoint]');
      hit?.classList.add('rule-drop-target');
      ghost.textContent = hit ? '＋ New rule → this node' : '＋ New rule';
    }
    ghost.style.left = `${event.clientX}px`;
    ghost.style.top = `${event.clientY}px`;
    const canvas = document.querySelector('.topology-canvas');
    const rect = canvas?.getBoundingClientRect();
    canvas?.classList.toggle('drop-active', !!rect && event.clientX >= rect.left && event.clientX <= rect.right && event.clientY >= rect.top && event.clientY <= rect.bottom);
  }
  function clean() {
    target.removeEventListener('pointerup', finish);
    target.removeEventListener('pointercancel', clean);
    target.removeEventListener('pointermove', move);
    ghost?.remove();
    document.querySelectorAll('.rule-drop-target').forEach(n => n.classList.remove('rule-drop-target'));
    document.querySelector('.topology-canvas')?.classList.remove('drop-active');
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
