import * as THREE from 'three';

export type Position = [number, number, number];

/** Use the same world-space attachment point for visible markers and rule ends. */
export function endpointAnchor(id: string, position: Position): Position {
  return [position[0], position[1] + .7, position[2] - (id.startsWith('zone:') && id !== 'zone:Any' ? 2.5 : 0)];
}

export function connectionCurve(a: Position, b: Position, lane: number): THREE.Curve<THREE.Vector3> {
  const start = new THREE.Vector3(...a), end = new THREE.Vector3(...b);
  const height = Math.max(a[1], b[1]) + 3 + lane;
  if (start.distanceToSquared(end) < .0001) {
    return new THREE.CubicBezierCurve3(start, new THREE.Vector3(a[0] - 2 - lane, height, a[2]), new THREE.Vector3(a[0] + 2 + lane, height, a[2]), end);
  }
  return new THREE.QuadraticBezierCurve3(start, new THREE.Vector3((a[0] + b[0]) / 2, height, (a[2] + b[2]) / 2), end);
}
