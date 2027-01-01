// A Wi-Fi access point on one of the router's own radios: what the network
// editor offers and checks. Kept free of imports so it can be tested as it is.

export type WifiBand = '2.4' | '5';
export type WifiSecurity = 'wpa2' | 'open';
export type AccessPoint = {
  /** Names the stored passphrase. Never shown. */
  id: string;
  ssid: string;
  band: WifiBand;
  channel: number;
  /** Channel width in MHz. */
  width: number;
  /** Two-letter country code: which channels the radio may use. */
  country: string;
  security: WifiSecurity;
  hidden: boolean;
  isolate: boolean;
};

/** What the router says of a radio: `null` where it could not be asked. */
export type Radio = { interface: string; accessPoint: boolean | null; band24: boolean; band5: boolean };
export type ApState = 'running' | 'starting' | 'stopped' | 'failed' | 'no-passphrase' | 'no-interface';

/** The 5 GHz channels offered: those that need no radar detection. */
export const CHANNELS_5 = [36, 40, 44, 48, 149, 153, 157, 161, 165];
const CHANNELS_24 = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];

export const channels = (band: WifiBand): number[] => (band === '5' ? CHANNELS_5 : CHANNELS_24);

/** The widths a channel can be the main channel of. */
export function widths(band: WifiBand, channel: number): number[] {
  return band === '5' && channel !== 165 && CHANNELS_5.includes(channel) ? [20, 40, 80] : [20];
}

/** What a channel is called in the list, with a word on the ones worth choosing. */
export function channelLabel(band: WifiBand, channel: number): string {
  if (band === '2.4') return [1, 6, 11].includes(channel) ? `${channel} (one of the three that do not overlap)` : `${channel}`;
  return channel >= 149 ? `${channel} (upper band)` : `${channel}`;
}

/** An id for a new access point: it only ever names the stored passphrase. */
export function newApId(existing: string[], random: () => string = () => Math.random().toString(36).slice(2, 10)): string {
  for (;;) {
    const id = `ap-${random()}`;
    if (!existing.includes(id)) return id;
  }
}

/** The settings a new access point starts with: 5 GHz where the radio has it, on a channel every country allows. */
export function newAccessPoint(id: string, name: string, country: string | null | undefined, radio?: Radio | null): AccessPoint {
  const band: WifiBand = radio && !radio.band5 ? '2.4' : '5';
  return { id, ssid: name.trim().slice(0, 32), band, channel: band === '5' ? 36 : 6, width: band === '5' ? 80 : 20, country: (country || '').toUpperCase(), security: 'wpa2', hidden: false, isolate: false };
}

/** The same access point on another band, on that band's usual channel. */
export function onBand(ap: AccessPoint, band: WifiBand): AccessPoint {
  if (band === ap.band) return ap;
  return { ...ap, band, channel: band === '5' ? 36 : 6, width: band === '5' ? 80 : 20 };
}

/** The same access point on another channel, as wide as it was if that channel allows it. */
export function onChannel(ap: AccessPoint, channel: number): AccessPoint {
  const allowed = widths(ap.band, channel);
  return { ...ap, channel, width: allowed.includes(ap.width) ? ap.width : allowed[allowed.length - 1] };
}

const bytes = (text: string): number => new TextEncoder().encode(text).length;

export function ssidProblem(ssid: string): string | null {
  if (!ssid) return 'Give the Wi-Fi network a name.';
  if (ssid.trim() !== ssid) return 'The Wi-Fi name cannot begin or end with a space.';
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f-\u009f]/.test(ssid)) return 'The Wi-Fi name has a character in it that cannot be shown.';
  if (bytes(ssid) > 32) return 'The Wi-Fi name is too long: 32 characters at most, fewer with accents or emoji.';
  return null;
}

export function passphraseProblem(passphrase: string): string | null {
  if (passphrase.length < 8) return 'A Wi-Fi passphrase has at least 8 characters.';
  if (passphrase.length > 63) return 'A Wi-Fi passphrase has at most 63 characters.';
  if (!/^[\x20-\x7e]+$/.test(passphrase)) return 'A Wi-Fi passphrase takes letters, digits, punctuation and spaces, but no accents or emoji.';
  if (passphrase.trim() !== passphrase) return 'A Wi-Fi passphrase cannot begin or end with a space.';
  return null;
}

export function countryProblem(country: string): string | null {
  return /^[A-Z]{2}$/.test(country) ? null : 'Give the country the router is in as its two-letter code, such as US, GB or NL.';
}

/** The first thing wrong with an access point's settings, or `null`. */
export function apProblem(ap: AccessPoint): string | null {
  const basic = ssidProblem(ap.ssid) || countryProblem(ap.country);
  if (basic) return basic;
  if (!channels(ap.band).includes(ap.channel)) return `Channel ${ap.channel} is not offered on ${ap.band} GHz.`;
  if (!widths(ap.band, ap.channel).includes(ap.width)) return `Channel ${ap.channel} cannot be ${ap.width} MHz wide.`;
  return null;
}

/** What the router's own radio rules out, if it could be asked. */
export function radioProblem(ap: AccessPoint, radio: Radio | null | undefined): string | null {
  if (!radio) return null;
  if (radio.accessPoint === false) return `The driver of ${radio.interface} cannot run an access point.`;
  if (ap.band === '5' && !radio.band5) return `The radio of ${radio.interface} has no 5 GHz band.`;
  if (ap.band === '2.4' && !radio.band24) return `The radio of ${radio.interface} has no 2.4 GHz band.`;
  return null;
}

/** An access point's state in a few words, and whether it is good news. */
export function apStateWords(state: ApState | undefined, stations: number | null | undefined): { text: string; tone: 'up' | 'down' | 'pending' } {
  switch (state) {
    case 'running': return { text: stations == null ? 'on the air' : `on the air · ${stations} joined`, tone: 'up' };
    case 'starting': return { text: 'starting', tone: 'pending' };
    case 'failed': return { text: 'failed to start', tone: 'down' };
    case 'no-passphrase': return { text: 'no passphrase stored', tone: 'down' };
    case 'no-interface': return { text: 'radio not plugged in', tone: 'pending' };
    case 'stopped': return { text: 'not running', tone: 'down' };
    default: return { text: 'not applied yet', tone: 'pending' };
  }
}

/** A line for the networks table: the Wi-Fi name and where it is. */
export function apSummary(ap: AccessPoint): string {
  return `Wi-Fi ${ap.ssid} · ${ap.band} GHz, channel ${ap.channel}${ap.security === 'open' ? ' · no passphrase' : ''}`;
}
