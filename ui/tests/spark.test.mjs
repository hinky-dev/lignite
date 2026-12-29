import test from 'node:test';
import assert from 'node:assert/strict';
import { nearestDot, roundUp, sparkShape, sparkSummary } from '../src/spark.ts';

const frame = { end: 7200, span: 3600, width: 300, height: 40 };
const every = (n, f) => Array.from({ length: n }, (_, i) => ({ t: 3600 + (i + 1) * 30, v: f(i) }));

test('an hour of readings fills the width, oldest left, newest at the right edge', () => {
  const s = sparkShape(every(120, i => i), frame);
  assert.equal(s.dots.length, 120);
  assert.equal(s.dots[119].x, 300);
  assert.ok(s.dots[0].x > 0 && s.dots[0].x < 5);
  assert.ok(s.dots.every((d, i) => !i || d.x > s.dots[i - 1].x));
  assert.ok(s.line.startsWith('M') && s.line.split('L').length === 120 && !s.line.slice(1).includes('M'), 'one unbroken line');
  assert.ok(s.area.endsWith('Z'));
});

test('height is the value measured from zero, against a round number above the highest', () => {
  const s = sparkShape([{ t: 7000, v: 0 }, { t: 7100, v: 60 }, { t: 7200, v: 120 }], frame);
  assert.equal(s.max, 200);
  const [zero, mid, high] = s.dots.map(d => d.y);
  assert.equal(zero, 39, 'nothing sits on the baseline');
  assert.ok(high < mid && mid < zero);
  assert.ok(Math.abs((zero - mid) - (mid - high)) < 0.02, 'equal steps in value are equal steps in height');
  assert.ok(Math.abs((zero - high) / (zero - 2) - 0.6) < 0.01, '120 of 200 reaches six tenths of the way up');
  // A flat line of zeros stays at the bottom rather than dividing by nothing.
  assert.ok(sparkShape([{ t: 7000, v: 0 }, { t: 7200, v: 0 }], frame).dots.every(d => d.y === 39));
  // A given top is kept, and a reading above it stops at the top instead of leaving the drawing.
  const capped = sparkShape([{ t: 7000, v: 5 }, { t: 7200, v: 50 }], { ...frame, max: 10 });
  assert.deepEqual([capped.max, capped.dots[1].y], [10, 2]);
  for (const [value, round] of [[0, 1], [0.07, 0.1], [0.3, 0.5], [1, 1], [1.2, 2], [4.9, 5], [83e6, 1e8], [199e6, 2e8], [NaN, 1]]) assert.ok(Math.abs(roundUp(value) - round) < round * 1e-9, `${value}`);
});

test('part of an hour is drawn where it happened, and what is older is left out', () => {
  const s = sparkShape([{ t: 100, v: 9 }, { t: 6900, v: 1 }, { t: 7200, v: 2 }], frame);
  assert.deepEqual(s.dots.map(d => d.t), [6900, 7200]);
  assert.equal(s.dots[0].x, 275, 'five minutes ago is five minutes from the right edge');
  assert.equal(sparkShape([], frame).line, '');
  assert.deepEqual(sparkShape([], frame).dots, []);
  // Readings out of order are put in order; a reading that is not a number is left out.
  assert.deepEqual(sparkShape([{ t: 7200, v: 2 }, { t: 7000, v: NaN }, { t: 6900, v: 1 }], frame).dots.map(d => d.t), [6900, 7200]);
});

test('a gap in the readings is a gap in the line', () => {
  const points = [{ t: 6000, v: 1 }, { t: 6030, v: 2 }, { t: 6600, v: 3 }, { t: 6630, v: 4 }, { t: 7200, v: 5 }];
  const s = sparkShape(points, { ...frame, gap: 75 });
  assert.equal(s.line.split('M').length - 1, 3, 'three runs');
  assert.equal(s.area.split('Z').length - 1, 3);
  assert.ok(/M\d+(\.\d+)?,\d+(\.\d+)?L300,/.test(s.line.slice(s.line.lastIndexOf('M'))), 'a reading by itself still shows, as a short dash');
  assert.equal(sparkShape(points, frame).line.split('M').length - 1, 1, 'with no gap length given, everything is joined');
});

test('pointing at the line finds the nearest reading; the line can be put in words', () => {
  const s = sparkShape(every(120, i => i), frame);
  assert.equal(nearestDot(s.dots, 300).t, 7200);
  assert.equal(nearestDot(s.dots, -40).t, 3630);
  assert.ok(Math.abs(nearestDot(s.dots, 150).x - 150) <= 1.25);
  assert.equal(nearestDot([], 10), null);
  const mbps = v => `${v} Mbps`;
  assert.equal(sparkSummary('Download rate', [{ t: 1, v: 40 }, { t: 2, v: 90 }, { t: 3, v: 55 }], mbps), 'Download rate over the last hour: now 55 Mbps, highest 90 Mbps, lowest 40 Mbps.');
  assert.equal(sparkSummary('Download rate', [], mbps), 'Download rate: no readings yet.');
});
