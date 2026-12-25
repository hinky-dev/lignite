import test from 'node:test';
import assert from 'node:assert/strict';
import { folderProblem, folderStatus, serverState } from '../src/media.ts';

test('a folder is checked before it goes into the draft', () => {
  const have = ['/srv/media/films', '/srv/music'];
  assert.equal(folderProblem('/srv/photos', have), '');
  assert.equal(folderProblem('/srv/media/films 2', have), '', 'a name that only starts the same is another folder');
  assert.equal(folderProblem('/srv/musical', have), '');
  assert.match(folderProblem('', have), /Type the folder/);
  for (const bad of ['srv/media', '/', '/srv/../etc', '/srv/a,b', '/srv/a\nmedia_dir=/etc', '/srv/é'])
    assert.match(folderProblem(bad, have), /absolute path/, JSON.stringify(bad));
  assert.match(folderProblem('/srv/photos/', have), /trailing slash/);
  assert.match(folderProblem('/srv/lignite/s3/photos', have), /kept in S3/);
  for (const overlap of ['/srv/music', '/srv/media', '/srv/media/films/new', '/srv'])
    assert.match(folderProblem(overlap, have), /inside, or around/, overlap);
});

test('what the router says about a folder', () => {
  assert.deepEqual(folderStatus('ok', true), { text: 'Readable', tone: 'up' });
  assert.equal(folderStatus('missing', true).text, 'Not on the router');
  assert.equal(folderStatus('unreadable', true).tone, 'down');
  assert.equal(folderStatus('unknown', true).text, 'Not checked');
  assert.equal(folderStatus('ok', false).text, 'Not applied yet', 'a folder only in the draft');
  assert.equal(folderStatus(undefined, true).text, 'Not applied yet');
});

test('whether the media server is running', () => {
  const up = { installed: true, active: true }, down = { installed: true, active: false }, absent = { installed: false, active: false };
  assert.equal(serverState(true, true, up).text, 'Running');
  assert.equal(serverState(true, true, down).text, 'Not running');
  assert.equal(serverState(true, true, null).text, 'Checking…');
  assert.equal(serverState(true, false, absent).text, 'Installed from Debian when you apply');
  assert.equal(serverState(true, false, down).text, 'Starts when you apply');
  assert.equal(serverState(false, true, up).text, 'Running until you apply');
  assert.equal(serverState(false, false, absent).text, 'Off');
  assert.equal(serverState(false, true, down).text, 'Off');
});
