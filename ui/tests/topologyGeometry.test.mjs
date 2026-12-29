import test from 'node:test';
import assert from 'node:assert/strict';
import {connectionCurve} from '../src/topologyGeometry.ts';

test('a rule line starts and ends exactly at its two ends, whatever its lane',()=>{
  const a=[3,.56,-2], b=[-5,.06,6];
  for(const lane of [0,1,2]) {
    const curve=connectionCurve(a,b,lane);
    assert.deepEqual(curve.getPoint(0).toArray(),a);
    assert.deepEqual(curve.getPoint(1).toArray(),b);
    assert.ok(curve.getPoint(.5).y>a[1]);
  }
  assert.ok(connectionCurve(a,b,1).getPoint(.5).y>connectionCurve(a,b,0).getPoint(.5).y,'a second rule between the same ends runs higher');
  assert.deepEqual(a,[3,.56,-2]);
});

test('short lines stay low, long ones rise, none without limit',()=>{
  const top=(a,b)=>connectionCurve(a,b,0).getPoint(.5).y;
  const near=top([0,0,0],[1.3,0,0]), far=top([0,0,0],[12,0,0]), farther=top([0,0,0],[80,0,0]);
  assert.ok(near<far);
  assert.equal(far>farther-.001&&farther<3,true);
});

test('a rule from an endpoint to itself is a visible loop with a usable arrow tangent',()=>{
  const a=[5,.06,-4],curve=connectionCurve(a,a,0);
  assert.deepEqual(curve.getPoint(0).toArray(),a);
  assert.deepEqual(curve.getPoint(1).toArray(),a);
  assert.ok(curve.getPoint(.5).distanceTo(curve.getPoint(0))>1);
  assert.ok(curve.getTangent(.68).length()>.99);
});
