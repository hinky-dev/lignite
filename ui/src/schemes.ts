// The console's colour schemes. A scheme is a handful of colours and what is made of them; which one is in
// use is kept in the browser, like the light or dark theme, and chosen on the System page. Pure, so it can be
// tested; store.ts keeps the choice and puts it on the page.
//
// Most of a scheme lives in style.css, under `data-scheme`. What is here is what cannot be read from a
// stylesheet: the colours the 3D map is drawn in, and what the System page shows of each scheme. The network
// colours are in both places, and a test keeps them the same.

export type Scheme = 'ember' | 'glacier' | 'beacon';
export const SCHEMES: Scheme[] = ['ember', 'glacier', 'beacon'];
export const SCHEME_KEY = 'lignite-scheme';
export const DEFAULT_SCHEME: Scheme = 'ember';

/** The colours the 3D map is drawn in. The map is dark in either theme. */
export interface MapColours {
  background: string; ambient: string; sun: string; gridMajor: string; gridMinor: string;
  /** The ring that stands for any network. */
  ring: string;
  /** The router, and a device with no network colour of its own. */
  device: string;
  /** What a device's colour fades towards when the router has never seen it. */
  unseen: string;
  /** The glow of the device that is picked, and the ring drawn around it. */
  picked: string; mark: string;
  allow: string; block: string;
}

export interface SchemeInfo {
  name: string;
  /** One line for the System page. */
  summary: string;
  /** The colours the scheme was made from, as given. */
  colours: string[];
  /** The sidebar's colour, the mark's blend and the name's blend, for the sample on the System page. */
  sidebar: string; markBlend: string; wordBlend: string;
  /** One colour per network, in the order networks are listed; the first four are the furthest apart. */
  zones: string[];
  map: MapColours;
}

export const SCHEME_INFO: Record<Scheme, SchemeInfo> = {
  ember: {
    name: 'Ember',
    summary: 'Wine, cream, sand and two browns, after the coal the router is named for.',
    colours: ['#6e0d25', '#ffffb3', '#dcab6b', '#774e24', '#6a381f'],
    sidebar: '#1e130c',
    markBlend: 'linear-gradient(135deg,#6e0d25 8%,#dcab6b 58%,#ffffb3 100%)',
    wordBlend: 'linear-gradient(90deg,#dcab6b,#ffffb3)',
    zones: ['#dcab6b', '#7fc4e8', '#c4506a', '#ffffb3', '#9a8cf0', '#a86a9e'],
    map: { background: '#15100c', ambient: '#f0e6d6', sun: '#fff2d8', gridMajor: '#33291f', gridMinor: '#231b14', ring: '#d9cdb8', device: '#f3ead8', unseen: '#857a6c', picked: '#5a2a1c', mark: '#ffffb3', allow: '#8fe36b', block: '#ff3b30' },
  },
  glacier: {
    name: 'Glacier',
    summary: 'A teal on two pale greys, with a blue-black for the dark.',
    colours: ['#147796', '#e6efef', '#dae5e5', '#010b11'],
    sidebar: '#020b10',
    markBlend: 'linear-gradient(135deg,#147796 8%,#dae5e5 62%,#e6efef 100%)',
    wordBlend: 'linear-gradient(90deg,#147796 -25%,#dae5e5 70%,#e6efef)',
    zones: ['#4fb3d4', '#e0a458', '#e6efef', '#d9788c', '#7d8fe8', '#a86a9e'],
    map: { background: '#01080c', ambient: '#dce9ee', sun: '#eaf6ff', gridMajor: '#0e2530', gridMinor: '#07161d', ring: '#b8cbd3', device: '#e6efef', unseen: '#6c7a82', picked: '#0d4458', mark: '#e6efef', allow: '#8fe36b', block: '#ff3b30' },
  },
  beacon: {
    name: 'Beacon',
    summary: 'A sky blue over three navies, with reds for the mark and the page you are on.',
    colours: ['#72bad5', '#0e4c6d', '#03324e', '#01263d', '#ef4043', '#be1e2d', '#c43240'],
    sidebar: '#00263e',
    markBlend: 'linear-gradient(135deg,#72bad5 15%,#c43240 62%,#ef4043 100%)',
    wordBlend: 'linear-gradient(90deg,#72bad5 25%,#ef4043)',
    zones: ['#72bad5', '#e0a458', '#e3eef5', '#9a8cf0', '#d9788c', '#a86a9e'],
    map: { background: '#011a2b', ambient: '#dbe8f2', sun: '#eaf4ff', gridMajor: '#0a3a55', gridMinor: '#04283d', ring: '#b4c8d6', device: '#e3eef5', unseen: '#6f8496', picked: '#7a1420', mark: '#ef4043', allow: '#8fe36b', block: '#ef4043' },
  },
};

/** What a stored value means. Anything unknown, or nothing stored, is the first scheme. */
export const readScheme = (stored: string | null | undefined): Scheme => (SCHEMES.includes(stored as Scheme) ? (stored as Scheme) : DEFAULT_SCHEME);

/** What the root element's `data-scheme` should be: nothing for the first scheme, whose colours the stylesheet starts from. */
export const schemeAttribute = (scheme: Scheme): Scheme | null => (scheme === DEFAULT_SCHEME ? null : scheme);

/** The colour of the network at a place in the list, in a scheme. Past the last colour they start again. */
export function zoneColor(index: number, scheme: Scheme = DEFAULT_SCHEME) {
  const palette = SCHEME_INFO[scheme].zones;
  return palette[((index % palette.length) + palette.length) % palette.length];
}

/** The same colour for a stylesheet, which follows the scheme by itself. */
export const zoneVariable = (index: number) => `var(--zone-${((index % 6) + 6) % 6})`;
