import test from 'node:test';
import assert from 'node:assert/strict';
import { apProblem, apStateWords, apSummary, channelLabel, channels, CHANNELS_5, countryProblem, newAccessPoint, newApId, onBand, onChannel, passphraseProblem, radioProblem, ssidProblem, widths } from '../src/wifi.ts';

const ap = (extra = {}) => ({ id: 'ap-1', ssid: 'Home', band: '5', channel: 36, width: 80, country: 'US', security: 'wpa2', hidden: false, isolate: false, ...extra });

test('the channels and widths on offer', () => {
  assert.deepEqual(channels('2.4'), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]);
  assert.deepEqual(channels('5'), [36, 40, 44, 48, 149, 153, 157, 161, 165]);
  assert.equal(channels('5'), CHANNELS_5);
  assert.deepEqual(widths('2.4', 6), [20], '2.4 GHz is never wider');
  assert.deepEqual(widths('5', 36), [20, 40, 80]);
  assert.deepEqual(widths('5', 161), [20, 40, 80]);
  assert.deepEqual(widths('5', 165), [20], '165 stands alone');
  assert.deepEqual(widths('5', 52), [20], 'a channel that is not offered has no wide form');
  assert.equal(channelLabel('2.4', 6), '6 (one of the three that do not overlap)');
  assert.equal(channelLabel('2.4', 3), '3');
  assert.equal(channelLabel('5', 36), '36');
  assert.equal(channelLabel('5', 149), '149 (upper band)');
});

test('a new access point starts on settings that work almost anywhere', () => {
  let n = 0;
  assert.equal(newApId([], () => 'abc'), 'ap-abc');
  assert.equal(newApId(['ap-0'], () => String(n++)), 'ap-1', 'an id in use is passed over');
  assert.deepEqual(newAccessPoint('ap-1', ' Guest ', 'us'), { id: 'ap-1', ssid: 'Guest', band: '5', channel: 36, width: 80, country: 'US', security: 'wpa2', hidden: false, isolate: false });
  // A radio that has no 5 GHz starts on 2.4; one that could not be asked is not ruled out.
  assert.deepEqual([newAccessPoint('a', 'x', null, { interface: 'wlan1', accessPoint: true, band24: true, band5: false }).band, newAccessPoint('a', 'x', null, { interface: 'wlan1', accessPoint: null, band24: true, band5: true }).band], ['2.4', '5']);
  assert.equal(newAccessPoint('a', 'x', null).country, '', 'the country is never guessed');
  assert.equal(newAccessPoint('a', 'n'.repeat(40), 'US').ssid.length, 32);
});

test('changing band or channel keeps the settings possible', () => {
  assert.deepEqual(onBand(ap(), '2.4'), ap({ band: '2.4', channel: 6, width: 20 }));
  assert.deepEqual(onBand(ap({ band: '2.4', channel: 11, width: 20 }), '5'), ap());
  assert.equal(onBand(ap({ channel: 149 }), '5').channel, 149, 'the same band changes nothing');
  assert.deepEqual(onChannel(ap(), 149), ap({ channel: 149 }));
  assert.deepEqual(onChannel(ap(), 165), ap({ channel: 165, width: 20 }), 'too wide for the new channel: as wide as it allows');
  assert.equal(onChannel(ap({ width: 40 }), 44).width, 40);
});

test('what may be typed', () => {
  assert.equal(ssidProblem('Home'), null);
  assert.equal(ssidProblem('Café du Nord'), null);
  assert.match(ssidProblem(''), /Give the Wi-Fi network a name/);
  assert.match(ssidProblem(' Home'), /begin or end with a space/);
  assert.match(ssidProblem('Ho\tme'), /cannot be shown/);
  assert.equal(ssidProblem('x'.repeat(32)), null);
  assert.match(ssidProblem('x'.repeat(33)), /too long/);
  assert.match(ssidProblem('é'.repeat(17)), /too long/, '32 bytes, not 32 characters');

  assert.equal(passphraseProblem('correct horse'), null);
  assert.equal(passphraseProblem('x'.repeat(63)), null);
  assert.match(passphraseProblem('short'), /at least 8/);
  assert.match(passphraseProblem('x'.repeat(64)), /at most 63/);
  assert.match(passphraseProblem('caféteria'), /no accents or emoji/);
  assert.match(passphraseProblem(' leading1'), /begin or end with a space/);

  assert.equal(countryProblem('US'), null);
  for (const bad of ['', 'us', 'USA', '00', 'U1']) assert.match(countryProblem(bad), /two-letter code/, bad);
});

test('the first thing wrong with an access point is said', () => {
  assert.equal(apProblem(ap()), null);
  assert.equal(apProblem(ap({ band: '2.4', channel: 13, width: 20 })), null);
  assert.match(apProblem(ap({ ssid: '' })), /name/);
  assert.match(apProblem(ap({ country: '' })), /two-letter code/);
  assert.equal(apProblem(ap({ channel: 52 })), 'Channel 52 is not offered on 5 GHz.');
  assert.equal(apProblem(ap({ channel: 165 })), 'Channel 165 cannot be 80 MHz wide.');
  assert.equal(apProblem(ap({ band: '2.4', channel: 6, width: 40 })), 'Channel 6 cannot be 40 MHz wide.');

  // What the router's radio rules out, when it could be asked.
  const radio = (extra = {}) => ({ interface: 'wlan1', accessPoint: true, band24: true, band5: true, ...extra });
  assert.equal(radioProblem(ap(), null), null);
  assert.equal(radioProblem(ap(), radio()), null);
  assert.equal(radioProblem(ap(), radio({ accessPoint: null })), null, 'not known is not a no');
  assert.equal(radioProblem(ap(), radio({ accessPoint: false })), 'The driver of wlan1 cannot run an access point.');
  assert.equal(radioProblem(ap(), radio({ band5: false })), 'The radio of wlan1 has no 5 GHz band.');
  assert.equal(radioProblem(ap({ band: '2.4', channel: 6, width: 20 }), radio({ band24: false })), 'The radio of wlan1 has no 2.4 GHz band.');
});

test('an access point is summed up in a line, and its state in a few words', () => {
  assert.equal(apSummary(ap()), 'Wi-Fi Home · 5 GHz, channel 36');
  assert.equal(apSummary(ap({ band: '2.4', channel: 6, security: 'open' })), 'Wi-Fi Home · 2.4 GHz, channel 6 · no passphrase');
  assert.deepEqual(apStateWords('running', 3), { text: 'on the air · 3 joined', tone: 'up' });
  assert.deepEqual(apStateWords('running', null), { text: 'on the air', tone: 'up' });
  assert.deepEqual(apStateWords('running', 0), { text: 'on the air · 0 joined', tone: 'up' });
  assert.deepEqual(['starting', 'failed', 'no-passphrase', 'no-interface', 'stopped', undefined].map(s => apStateWords(s, null).text), ['starting', 'failed to start', 'no passphrase stored', 'radio not plugged in', 'not running', 'not applied yet']);
});
