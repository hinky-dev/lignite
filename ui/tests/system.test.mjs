import test from 'node:test';
import assert from 'node:assert/strict';
import { loadMeter, memoryMeter, swapMeter } from '../src/system.ts';

test('load is read against the number of cores', () => {
  assert.deepEqual(loadMeter(0.6, 6), { fraction: 0.6 / 6, level: 'ok', figure: '0.60 of 6 cores', note: '' });
  assert.equal(loadMeter(4.5, 6).level, 'warning');
  assert.equal(loadMeter(4.5, 6).note, 'Busy');
  const over = loadMeter(9, 6);
  assert.deepEqual([over.fraction, over.level, over.note], [1, 'serious', 'Overloaded: work is queueing']);
  assert.equal(loadMeter(0.5, 1).figure, '0.50 of 1 core');
  assert.equal(loadMeter(0.5, 0).fraction, 0.5, 'a core count of zero is treated as one');
});

test('memory in use is the total less what is still available', () => {
  const m = memoryMeter(16 * 1048576, 12 * 1048576);
  assert.deepEqual([m.fraction, m.level, m.figure, m.note], [0.25, 'ok', '4.0 GB of 16 GB · 25%', '']);
  assert.equal(memoryMeter(16 * 1048576, 2.5 * 1048576).level, 'warning');
  assert.equal(memoryMeter(16 * 1048576, 1 * 1048576).note, 'Nearly full');
  assert.equal(memoryMeter(1048576, 524288).figure, '512 MB of 1.0 GB · 50%');
  assert.deepEqual([memoryMeter(0, 0).fraction, memoryMeter(0, 0).figure], [0, '—']);
  assert.equal(memoryMeter(1000, 5000).fraction, 0, 'never negative');
});

test('swap is only shown when the router has any', () => {
  assert.equal(swapMeter(0, 0), null);
  assert.deepEqual([swapMeter(4 * 1048576, 4 * 1048576).fraction, swapMeter(4 * 1048576, 4 * 1048576).level], [0, 'ok']);
  assert.equal(swapMeter(4 * 1048576, 3 * 1048576).level, 'warning');
  assert.equal(swapMeter(4 * 1048576, 1 * 1048576).level, 'serious');
});

import { memorySize } from '../src/system.ts';

test('an amount of memory is split into its figure and unit for a headline', () => {
  assert.deepEqual(memorySize(3.4 * 1048576), { value: '3.4', unit: 'GB' });
  assert.deepEqual(memorySize(31.2 * 1048576), { value: '31', unit: 'GB' });
  assert.deepEqual(memorySize(512 * 1024), { value: '512', unit: 'MB' });
  assert.deepEqual(memorySize(0), { value: '0', unit: 'MB' });
});
