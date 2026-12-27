import test from 'node:test';
import assert from 'node:assert/strict';
import { actions, destinationProblem, encryptionText, filesystemText, hardware, raidName, reminder, servedFrom, startingPoint, waiting } from '../src/drives.ts';

const volume = extra => ({
  device: '/dev/sdb1', name: 'sdb1', size: 1e12, disks: [], encrypted: false, encryption: null, unlocked: false, raid: null, filesystem: 'ext4', label: null, uuid: 'u1',
  mountpoint: null, readOnly: false, free: null, state: 'ready', note: null, remembered: null, suggested: '/mnt/sdb1', ...extra,
});

test('a destination is checked the way the router checks it', () => {
  for (const good of ['/mnt/archive', '/media/usb/films', '/srv/shared drive', '/mnt/a.b_c-d/2026']) assert.equal(destinationProblem(good), '', good);
  assert.match(destinationProblem(''), /Say where/);
  for (const bad of ['/', '/mnt', '/mnt/', '/srv', 'mnt/archive', '/home/sam/drive', '/etc', '/mntx/a', '/var/lib/lignite', `/mnt/${'a'.repeat(200)}`])
    assert.match(destinationProblem(bad), /under \/mnt, \/media or \/srv/, bad);
  for (const bad of ['/mnt/../etc', '/mnt/./a', '/mnt//a', '/mnt/a/', '/mnt/a\nb', "/mnt/a'b", '/mnt/a;b', '/mnt/ a', '/mnt/a ', '/mnt/é'])
    assert.match(destinationProblem(bad), /letters, digits/, JSON.stringify(bad));
  assert.match(destinationProblem('/srv/lignite/s3/photos'), /its own mounts/);
  assert.match(destinationProblem('/srv/lignite'), /its own mounts/);
});

test('the hardware under a volume is named once', () => {
  const wd = { name: 'sdb', model: 'WDC WD40EFAX', size: 4e12, transport: 'usb', removable: true };
  assert.equal(hardware([wd]), 'WDC WD40EFAX · USB');
  assert.equal(hardware([wd, { ...wd, name: 'sdc' }]), 'WDC WD40EFAX × 2 · USB');
  assert.equal(hardware([wd, { name: 'sdd', model: '', size: 1, transport: 'sata', removable: false }]), 'WDC WD40EFAX + sdd · USB, SATA');
  assert.equal(hardware([{ name: 'loop3', model: '', size: 1, transport: null, removable: false }]), 'loop3');
  assert.equal(hardware([{ ...wd, transport: 'fc' }]), 'WDC WD40EFAX · FC');
  assert.equal(raidName('raid1'), 'RAID 1');
  assert.equal(raidName('raid10'), 'RAID 10');
  assert.equal(raidName('member'), 'RAID member');
  assert.equal(raidName(null), '');
});

test('encryption and filesystem are said plainly', () => {
  assert.deepEqual(encryptionText(volume({})), { text: 'Not encrypted', tone: 'none' });
  assert.deepEqual(encryptionText(volume({ encrypted: true, encryption: 'LUKS2' })), { text: 'LUKS2 · locked', tone: 'pending' });
  assert.deepEqual(encryptionText(volume({ encrypted: true, encryption: 'LUKS2', unlocked: true })), { text: 'LUKS2 · unlocked', tone: 'up' });
  assert.equal(filesystemText(volume({})), 'ext4');
  assert.equal(filesystemText(volume({ filesystem: 'exfat' })), 'exFAT');
  assert.equal(filesystemText(volume({ filesystem: 'vfat' })), 'FAT');
  assert.equal(filesystemText(volume({ filesystem: null, state: 'locked' })), 'Shown once unlocked');
  assert.equal(filesystemText(volume({ filesystem: null, state: 'blank' })), '—');
});

test('each drive gets the buttons that fit its state', () => {
  assert.deepEqual(actions(volume({ state: 'mounted' })), ['unmount']);
  assert.deepEqual(actions(volume({ state: 'ready' })), ['mount']);
  assert.deepEqual(actions(volume({ state: 'locked', encrypted: true })), ['mount']);
  assert.deepEqual(actions(volume({ state: 'ready', encrypted: true, unlocked: true })), ['mount', 'lock']);
  assert.deepEqual(actions(volume({ state: 'stopped' })), ['start']);
  assert.deepEqual(actions(volume({ state: 'unsupported' })), []);
  assert.deepEqual(actions(volume({ state: 'blank' })), []);
});

test('the mount dialog starts where the drive went last time', () => {
  assert.deepEqual(startingPoint(volume({})), { destination: '/mnt/sdb1', readOnly: false, remembered: false });
  assert.deepEqual(startingPoint(volume({ remembered: { path: '/srv/archive', readOnly: true, mounted: false } })), { destination: '/srv/archive', readOnly: true, remembered: true });
  assert.deepEqual(startingPoint(volume({ readOnly: true })), { destination: '/mnt/sdb1', readOnly: true, remembered: false });
});

test('a drive that came unmounted without being asked is waiting; one unmounted on purpose is not', () => {
  const was = mounted => ({ path: '/mnt/12TB', readOnly: false, mounted });
  const list = [
    volume({ device: '/dev/a', state: 'locked', remembered: was(true) }),
    volume({ device: '/dev/b', state: 'ready', remembered: was(true) }),
    volume({ device: '/dev/c', state: 'mounted', remembered: was(true) }),
    volume({ device: '/dev/d', state: 'locked', remembered: was(false) }),
    volume({ device: '/dev/e', state: 'ready', remembered: null }),
    volume({ device: '/dev/f', state: 'stopped', remembered: was(true) }),
  ];
  assert.deepEqual(waiting(list).map(v => v.device), ['/dev/a', '/dev/b']);
});

test('the reminder names what has nothing to serve meanwhile', () => {
  const shares = [
    { name: 'films', path: '/mnt/12TB/films' },
    { name: 'everything', path: '/mnt/12TB' },
    { name: 'other', path: '/mnt/12TBx' },
    { name: 'cloud', path: '/mnt/12TB/cloud', s3: { bucket: 'b' } },
    { name: 'local', path: '/srv/share' },
  ];
  assert.deepEqual(servedFrom('/mnt/12TB', shares, ['/srv/music']), { shares: ['films', 'everything'], media: false });
  assert.deepEqual(servedFrom('/mnt/12TB', [], ['/mnt/12TB/music']), { shares: [], media: true });

  const drive = volume({ name: '12TB', state: 'locked', encrypted: true, remembered: { path: '/mnt/12TB', readOnly: false, mounted: true } });
  assert.deepEqual(reminder(drive, { shares: [], media: false }), {
    title: '12TB is attached but not mounted',
    text: 'It was mounted at /mnt/12TB until the router restarted or the drive was unplugged.',
    action: 'Unlock & mount',
  });
  assert.match(reminder(drive, { shares: ['films'], media: false }).text, /mounted again, the file share films has nothing to serve from it\.$/);
  assert.match(reminder(drive, { shares: ['films', 'music', 'backups'], media: false }).text, /the file shares films, music and backups have nothing/);
  assert.match(reminder(drive, { shares: ['films'], media: true }).text, /the file share films and the media server have nothing/);
  assert.match(reminder(drive, { shares: [], media: true }).text, /the media server has nothing/);
  assert.equal(reminder({ ...drive, state: 'ready' }, { shares: [], media: false }).action, 'Mount');
});
