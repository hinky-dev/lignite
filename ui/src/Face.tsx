// A person's picture: drawn in the browser from their name by DiceBear (https://www.dicebear.com),
// so nothing is uploaded or stored but the name of the style. The styles used are listed in
// people.ts; each is in the public domain (CC0 1.0).
import { Avatar, Style } from '@dicebear/core';
import cameo from '@dicebear/styles/cameo.json';
import gaze from '@dicebear/styles/gaze.json';
import initialFace from '@dicebear/styles/initial-face.json';
import marbles from '@dicebear/styles/marbles.json';
import moods from '@dicebear/styles/moods.json';
import rings from '@dicebear/styles/rings.json';
import shapeFace from '@dicebear/styles/shape-face.json';
import thumbs from '@dicebear/styles/thumbs.json';
import { parseLook, seedFor } from './people';

const definitions: Record<string, unknown> = { thumbs, 'shape-face': shapeFace, marbles, moods, cameo, 'initial-face': initialFace, gaze, rings };
const styles = new Map<string, Style>();
const drawn = new Map<string, string>();

/** The picture as an image address. It is shown through an <img>, where nothing inside it can run. */
export function faceUri(name: string, look?: string | null): string {
  const { style, variant } = parseLook(look, name);
  const key = `${style}\n${variant}\n${name}`;
  let uri = drawn.get(key);
  if (!uri) {
    let parsed = styles.get(style);
    if (!parsed) { parsed = new Style(definitions[style]); styles.set(style, parsed); }
    uri = new Avatar(parsed, { seed: seedFor(name, variant) }).toDataUri();
    if (drawn.size > 500) drawn.clear();
    drawn.set(key, uri);
  }
  return uri;
}

/** Decorative beside the person's name, which says who it is. */
export default function Face(props: { name: string; look?: string | null; size?: number; class?: string }) {
  return <img class={`face ${props.class || ''}`} src={faceUri(props.name, props.look)} width={props.size ?? 40} height={props.size ?? 40} alt="" draggable={false} />;
}
