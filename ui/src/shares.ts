// What the File sharing page says about a share that acts as its folder's owner. No imports, so the tests can load it directly.

export type ShareOwner = {
  share: string;
  /** acting: Samba acts as `user`. unknown: the folder has never been seen. root: the folder is root's. failed: no account could be made. */
  state: 'acting' | 'unknown' | 'root' | 'failed';
  user: string | null;
  group: string | null;
  /** Whether the folder is there now. When not, `user` is what it had when last seen. */
  present: boolean;
};

/** An account the router made for an owner number it had no name for reads better as the number. */
function who(name: string, kind: 'u' | 'g'): string {
  const made = new RegExp(`^lignite-${kind}(\\d+)$`).exec(name);
  return made ? `number ${made[1]}` : name;
}

/**
 * The line under a share that acts as its folder's owner. `applied` is whether
 * the router is running with the setting; `owner` is what it reports.
 */
export function ownerNote(applied: boolean, owner: ShareOwner | undefined): { text: string; tone: 'up' | 'pending' | 'down' } {
  if (!applied) return { text: 'Will act as the folder’s owner once applied', tone: 'pending' };
  if (!owner) return { text: 'Acts as the folder’s owner', tone: 'pending' };
  switch (owner.state) {
    case 'acting': {
      const as = `Files as ${who(owner.user || '', 'u')}${owner.group ? `, group ${who(owner.group, 'g')}` : ''}`;
      return owner.present ? { text: as, tone: 'up' } : { text: `${as} (as last seen; the folder is not there now)`, tone: 'pending' };
    }
    case 'unknown':
      return { text: 'The folder is not there, so its owner is not known yet. Mount the drive it is on.', tone: 'pending' };
    case 'root':
      return { text: 'The folder belongs to root, which a share never acts as. It acts as whoever signs in.', tone: 'down' };
    default:
      return { text: 'The router could not make an account for the folder’s owner. It acts as whoever signs in.', tone: 'down' };
  }
}

/** Why a share cannot be switched to act as its folder's owner, or '' when it can. */
export function ownerBlocked(share: { guest: boolean; s3?: unknown }): string {
  if (share.s3) return 'A share kept in S3 has no folder owner.';
  if (share.guest) return 'Not together with access without a password: anyone on the network would have the owner’s rights.';
  return '';
}
