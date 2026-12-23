import type { S3Backing } from './api';

/**
 * The narrowest IAM policy that lets a key serve a share: list the bucket (only
 * the folder, if one is set) and read, write and delete objects under it.
 */
export function s3Policy(s3: Pick<S3Backing, 'bucket' | 'prefix'>) {
  const bucket = `arn:aws:s3:::${s3.bucket || 'BUCKET'}`;
  const list: Record<string, unknown> = { Effect: 'Allow', Action: 's3:ListBucket', Resource: bucket };
  if (s3.prefix) list.Condition = { StringLike: { 's3:prefix': [s3.prefix, `${s3.prefix}/*`] } };
  return JSON.stringify({
    Version: '2012-10-17',
    Statement: [
      list,
      { Effect: 'Allow', Action: ['s3:GetObject', 's3:PutObject', 's3:DeleteObject', 's3:AbortMultipartUpload', 's3:ListMultipartUploadParts'], Resource: `${bucket}/${s3.prefix ? `${s3.prefix}/` : ''}*` },
    ],
  }, null, 2);
}
