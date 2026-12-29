import * as THREE from 'three';

export type Position = [number, number, number];

/**
 * The arc a rule's line follows between its two ends. Longer lines rise
 * higher, and each further rule between the same two ends takes a higher lane.
 * A rule from an endpoint to itself is drawn as a loop.
 */
export function connectionCurve(a: Position, b: Position, lane: number): THREE.Curve<THREE.Vector3> {
  const start = new THREE.Vector3(...a), end = new THREE.Vector3(...b);
  const distance = start.distanceTo(end);
  if (distance < .01) {
    const height = a[1] + 2.2 + lane * .8;
    return new THREE.CubicBezierCurve3(start, new THREE.Vector3(a[0] - 1.6 - lane * .6, height, a[2]), new THREE.Vector3(a[0] + 1.6 + lane * .6, height, a[2]), end);
  }
  const height = Math.max(a[1], b[1]) + Math.min(3.4, .9 + distance * .28) + lane * .8;
  return new THREE.QuadraticBezierCurve3(start, new THREE.Vector3((a[0] + b[0]) / 2, height, (a[2] + b[2]) / 2), end);
}
