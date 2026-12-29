// What the Drives page says about a drive. No imports, so the tests can load it directly.

import type { DriveUser } from './services';
export type DriveState = 'mounted' | 'ready' | 'locked' | 'stopped' | 'unsupported' | 'blank';
export type Disk = { name: string; model: string; size: number; transport: string | null; removable: boolean };
export type Volume = {
  /** What to name when asking for it to be mounted or unmounted. */
  device: string;
  name: string;
  size: number;
  disks: Disk[];
  encrypted: boolean;
  /** LUKS1 or LUKS2. */
  encryption: string | null;
  unlocked: boolean;
  raid: string | null;
  /** Unknown while an encrypted drive is locked. */
  filesystem: string | null;
  label: string | null;
  uuid: string | null;
  mountpoint: string | null;
  /** The services that serve folders on it while it is mounted. */
  users?: DriveUser[];
  readOnly: boolean;
  free: number | null;
  state: DriveState;
  note: string | null;
  /** Where it went last time. `mounted`: it was mounted when the router last had to do with it, so if it is not now, nobody asked for that. */
  remembered: { path: string; readOnly: boolean; mounted: boolean } | null;
  suggested: string;
};

const roots = ['/mnt', '/media', '/srv'];

/** Why a destination cannot be used, or '' when it can. The router checks again, and also that nothing is there. */
export function destinationProblem(path: string): string {
  const help = 'Choose a folder under /mnt, /media or /srv, such as /mnt/archive.';
  if (!path) return 'Say where to mount it. ' + help;
  const root = roots.find(r => path.startsWith(r + '/'));
  if (!root || path.length > 200 || path.length === root.length + 1) return help;
  for (const part of path.slice(root.length + 1).split('/'))
    if (!part || part === '.' || part === '..' || !/^[A-Za-z0-9._-]([A-Za-z0-9._ -]*[A-Za-z0-9._-])?$/.test(part))
      return 'Use letters, digits, spaces, dots, dashes and underscores in the folder’s name, without a trailing slash.';
  if (path === '/srv/lignite' || path.startsWith('/srv/lignite/')) return '/srv/lignite is where Lignite keeps its own mounts. Choose another folder.';
  return '';
}

const transports: Record<string, string> = { usb: 'USB', sata: 'SATA', nvme: 'NVMe', sas: 'SAS', mmc: 'Card', ata: 'ATA' };

/** "WDC WD40EFAX × 2 · USB": the hardware a volume sits on. */
export function hardware(disks: Disk[]): string {
  const seen = new Map<string, number>();
  for (const d of disks) {
    const model = d.model || d.name;
    seen.set(model, (seen.get(model) || 0) + 1);
  }
  const models = [...seen].map(([model, n]) => (n > 1 ? `${model} × ${n}` : model)).join(' + ');
  const how = [...new Set(disks.map(d => d.transport).filter(Boolean))].map(t => transports[t!] || t!.toUpperCase()).join(', ');
  return [models, how].filter(Boolean).join(' · ');
}

/** "RAID 1" for "raid1"; a drive that is one half of an array that is not running is a "RAID member". */
export function raidName(raid: string | null): string {
  if (!raid) return '';
  const level = /^raid(\d+)$/.exec(raid);
  return level ? `RAID ${level[1]}` : raid === 'member' ? 'RAID member' : raid.toUpperCase();
}

export function encryptionText(v: Volume): { text: string; tone: 'up' | 'pending' | 'none' } {
  if (!v.encrypted) return { text: 'Not encrypted', tone: 'none' };
  const kind = v.encryption || 'Encrypted';
  return v.unlocked ? { text: `${kind} · unlocked`, tone: 'up' } : { text: `${kind} · locked`, tone: 'pending' };
}

export function filesystemText(v: Volume): string {
  if (v.filesystem) return v.filesystem === 'vfat' ? 'FAT' : v.filesystem === 'exfat' ? 'exFAT' : v.filesystem === 'ntfs' ? 'NTFS' : v.filesystem;
  return v.state === 'locked' ? 'Shown once unlocked' : '—';
}

/** What can be done with a volume: the buttons its row gets. */
export function actions(v: Volume): Array<'mount' | 'unmount' | 'lock' | 'start'> {
  switch (v.state) {
    case 'mounted': return ['unmount'];
    case 'locked': return ['mount'];
    case 'ready': return v.encrypted && v.unlocked ? ['mount', 'lock'] : ['mount'];
    case 'stopped': return ['start'];
    default: return [];
  }
}

/** What the mount dialog starts with: where it went last time, or a folder named after the drive. */
export function startingPoint(v: Volume): { destination: string; readOnly: boolean; remembered: boolean } {
  return v.remembered
    ? { destination: v.remembered.path, readOnly: v.remembered.readOnly || v.readOnly, remembered: true }
    : { destination: v.suggested, readOnly: v.readOnly, remembered: false };
}

/** Drives that were mounted, are attached, and are not mounted now: what a restart or unplugging leaves behind. One unmounted on purpose is not among them. */
export function waiting(volumes: Volume[]): Volume[] {
  return volumes.filter(v => v.remembered?.mounted && (v.state === 'locked' || v.state === 'ready'));
}

/** What on the router is served from a folder: the names of file shares at or below it, and whether the media server has a folder there. */
export function servedFrom(folder: string, shares: Array<{ name: string; path: string; s3?: unknown }>, mediaFolders: string[]): { shares: string[]; media: boolean } {
  const inside = (path: string) => path === folder || path.startsWith(folder + '/');
  return { shares: shares.filter(s => !s.s3 && inside(s.path)).map(s => s.name), media: mediaFolders.some(inside) };
}

/** The reminder for a drive that is waiting to be mounted. */
export function reminder(v: Volume, served: { shares: string[]; media: boolean }): { title: string; text: string; action: string } {
  const users = [
    served.shares.length === 1 ? `the file share ${served.shares[0]}` : served.shares.length ? `the file shares ${served.shares.slice(0, -1).join(', ')} and ${served.shares[served.shares.length - 1]}` : '',
    served.media ? 'the media server' : '',
  ].filter(Boolean);
  const where = v.remembered?.path || '';
  return {
    title: `${v.name} is attached but not mounted`,
    text: `It was mounted at ${where} until the router restarted or the drive was unplugged.`
      + (users.length ? ` Until it is mounted again, ${users.join(' and ')} ${users.length > 1 || served.shares.length > 1 ? 'have' : 'has'} nothing to serve from it.` : ''),
    action: v.state === 'locked' ? 'Unlock & mount' : 'Mount',
  };
}
