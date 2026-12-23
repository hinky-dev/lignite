import test from 'node:test';
import assert from 'node:assert/strict';
import { s3Policy } from '../src/s3.ts';

test('policy for a whole bucket allows that bucket and nothing else', () => {
  const p = JSON.parse(s3Policy({ bucket: 'my-team-files', prefix: '' }));
  assert.equal(p.Statement.length, 2);
  assert.deepEqual(p.Statement[0], { Effect: 'Allow', Action: 's3:ListBucket', Resource: 'arn:aws:s3:::my-team-files' });
  assert.equal(p.Statement[1].Resource, 'arn:aws:s3:::my-team-files/*');
  assert.ok(p.Statement.every(s => s.Effect === 'Allow' && !JSON.stringify(s.Resource).includes('"*"')));
  assert.ok(!JSON.stringify(p).includes('s3:*'), 'no wildcard actions');
});

test('policy for a folder limits both listing and objects to that folder', () => {
  const p = JSON.parse(s3Policy({ bucket: 'my-team-files', prefix: 'shared/office' }));
  assert.deepEqual(p.Statement[0].Condition, { StringLike: { 's3:prefix': ['shared/office', 'shared/office/*'] } });
  assert.equal(p.Statement[1].Resource, 'arn:aws:s3:::my-team-files/shared/office/*');
});
