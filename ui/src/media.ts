// The media server card: what the console checks before a folder goes into the
// draft, and how it words what the router reports. Pure, so it can be tested.

export type MediaKind = 'all' | 'audio' | 'video' | 'pictures';
export type FolderState = 'ok' | 'missing' | 'unreadable' | 'unknown';

export const kindLabels: Record<MediaKind, string> = { all: 'Everything', audio: 'Music', video: 'Films and video', pictures: 'Pictures' };

const within = (path: string, dir: string) => path === dir || path.startsWith(`${dir}/`);

/** Why a folder cannot be added, or '' when it can. The router checks again and has the last word. */
export function folderProblem(path: string, existing: string[]): string {
  if (!path) return 'Type the folder’s path on the router, such as /srv/media.';
  if (!/^\/[A-Za-z0-9/_. -]*$/.test(path) || path.length > 255 || path === '/' || path.split('/').includes('..')) return 'A folder is an absolute path of letters, digits, spaces and / _ - . such as /srv/media.';
  if (path.endsWith('/') || path.endsWith(' ')) return 'Leave off the trailing slash.';
  if (within(path, '/srv/lignite/s3')) return 'Files kept in S3 cannot be served as media: the media server would download every one to read what it is.';
  if (existing.some(other => within(path, other) || within(other, path))) return 'This folder is the same as, inside, or around one already in the list.';
  return '';
}

/**
 * What the router says about a folder. `applied` is false for a folder that is
 * only in the draft: the router has not been told about it yet.
 */
export function folderStatus(state: FolderState | undefined, applied: boolean): { text: string; tone: 'up' | 'down' | 'pending' } {
  if (!applied || state === undefined) return { text: 'Not applied yet', tone: 'pending' };
  if (state === 'ok') return { text: 'Readable', tone: 'up' };
  if (state === 'missing') return { text: 'Not on the router', tone: 'down' };
  if (state === 'unreadable') return { text: 'Media server cannot read it', tone: 'down' };
  return { text: 'Not checked', tone: 'pending' };
}

/** One line on whether the server itself is running. */
export function serverState(draftOn: boolean, appliedOn: boolean, status: { installed: boolean; active: boolean } | null): { text: string; tone: 'up' | 'down' | 'pending' } {
  if (!draftOn) return appliedOn && status?.active ? { text: 'Running until you apply', tone: 'pending' } : { text: 'Off', tone: 'down' };
  if (!appliedOn) return { text: status?.installed === false ? 'Installed from Debian when you apply' : 'Starts when you apply', tone: 'pending' };
  if (!status) return { text: 'Checking…', tone: 'pending' };
  return status.active ? { text: 'Running', tone: 'up' } : { text: 'Not running', tone: 'down' };
}
