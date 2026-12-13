import test from 'node:test';
import assert from 'node:assert/strict';
import {endpointAnchor,connectionCurve} from '../src/topologyGeometry.ts';

test('rule ends attach to the same anchor used by host and region markers',()=>{
  for(const id of ['host-a','zone:WAN','zone:Any']) {
    const position=[3,.4,-2];
    const a=endpointAnchor(id,position), b=endpointAnchor('zone:LAN',[5,0,-4]);
    const curve=connectionCurve(a,b,0);
    assert.deepEqual(curve.getPoint(0).toArray(),a);
    assert.deepEqual(curve.getPoint(1).toArray(),b);
    assert.deepEqual(position,[3,.4,-2]);
  }
  assert.deepEqual(endpointAnchor('zone:WAN',[-5,0,-4]),[-5,.7,-6.5]);
});

test('moving a host updates its attached curve; parallel lanes keep fixed endpoints',()=>{
  const b=endpointAnchor('zone:LAN',[5,0,-4]);
  const a=endpointAnchor('host-a',[8,.4,6]);
  for(const lane of [0,1,2]) {
    const curve=connectionCurve(a,b,lane);
    assert.deepEqual(curve.getPoint(0).toArray(),a);
    assert.deepEqual(curve.getPoint(1).toArray(),b);
    assert.ok(curve.getPoint(.5).y>a[1]);
  }
});

test('same endpoint rules produce a visible loop with a usable arrow tangent',()=>{
  const a=endpointAnchor('zone:LAN',[5,0,-4]),curve=connectionCurve(a,a,0);
  assert.deepEqual(curve.getPoint(0).toArray(),a);
  assert.deepEqual(curve.getPoint(1).toArray(),a);
  assert.ok(curve.getPoint(.5).distanceTo(curve.getPoint(0))>1);
  assert.ok(curve.getTangent(.68).length()>.99);
});
