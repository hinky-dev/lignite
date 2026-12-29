import test from 'node:test';
import assert from 'node:assert/strict';
import { readTheme, shownTheme, themeAttribute, themeName, THEMES } from '../src/theme.ts';

test('the theme follows the system unless one was chosen', () => {
  assert.deepEqual([null, undefined, '', 'auto', 'DARK'].map(readTheme), ['system', 'system', 'system', 'system', 'system']);
  assert.deepEqual(['light', 'dark', 'system'].map(readTheme), ['light', 'dark', 'system']);
  assert.deepEqual([shownTheme('system', true), shownTheme('system', false), shownTheme('light', true), shownTheme('dark', false)], ['dark', 'light', 'light', 'dark']);
  // Following the system leaves the page unmarked, so the stylesheet's own rule decides.
  assert.deepEqual(THEMES.map(themeAttribute), [null, 'light', 'dark']);
  assert.deepEqual(THEMES.map(themeName), ['Follow the system', 'Light', 'Dark']);
});
