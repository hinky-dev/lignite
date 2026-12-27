// What the Drives page says about a drive. No imports, so the tests can load it directly.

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
  readOnly: boolean;
  free: number | null;
  state: DriveState;
  note: string | null;
  remembered: { path: string; readOnly: boolean } | null;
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
