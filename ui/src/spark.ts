// The geometry of a sparkline: a small line of one figure over a fixed span
// of time, drawn from a zero baseline. Pure, so it can be tested.

export type SparkPoint = { t: number; v: number };
export type SparkDot = { x: number; y: number; t: number; v: number };
export type SparkShape = {
  /** The line, as an SVG path. Broken where readings are missing, so a gap is not drawn as if it were measured. */
  line: string;
  /** The same, closed down to the baseline, for a faint fill. */
  area: string;
  /** Every reading inside the span, placed. */
  dots: SparkDot[];
  /** The value the top of the drawing stands for. */
  max: number;
};

/** A round number at or above `value`: 1, 2 or 5 times a power of ten. */
export function roundUp(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 1;
  const power = 10 ** Math.floor(Math.log10(value));
  const lead = value / power;
  return (lead <= 1 ? 1 : lead <= 2 ? 2 : lead <= 5 ? 5 : 10) * power;
}

/**
 * Places readings on a `width` by `height` drawing whose right edge is the
 * moment `end` and whose left edge is `span` seconds earlier. Height is the
 * value against `max` (a round number above the highest reading, unless
 * given), measured from zero at the bottom. Readings more than `gap` seconds
 * apart are not joined.
 */
export function sparkShape(points: SparkPoint[], opts: { end: number; span: number; width: number; height: number; max?: number; gap?: number }): SparkShape {
  const { end, span, width, height } = opts;
  const start = end - span, top = 2, floor = height - 1;
  const inside = points.filter(p => Number.isFinite(p.v) && p.t >= start && p.t <= end + 1).sort((a, b) => a.t - b.t);
  const max = opts.max && opts.max > 0 ? opts.max : roundUp(Math.max(0, ...inside.map(p => p.v)));
  const round = (n: number) => Math.round(n * 100) / 100;
  const dots = inside.map(p => ({
    x: round(Math.min(width, Math.max(0, ((p.t - start) / span) * width))),
    y: round(floor - Math.min(1, Math.max(0, p.v / max)) * (floor - top)),
    t: p.t, v: p.v,
  }));
  const gap = opts.gap ?? Infinity;
  let line = '', area = '', run: SparkDot[] = [];
  const close = () => {
    if (!run.length) return;
    // A reading with no neighbour still shows, as a short dash.
    const path = run.length === 1 ? `M${round(Math.max(0, run[0].x - 1))},${run[0].y}L${run[0].x},${run[0].y}` : run.map((d, i) => `${i ? 'L' : 'M'}${d.x},${d.y}`).join('');
    line += path;
    area += `${path}L${run[run.length - 1].x},${floor}L${round(Math.max(0, run[0].x - (run.length === 1 ? 1 : 0)))},${floor}Z`;
    run = [];
  };
  dots.forEach((d, i) => {
    if (i && d.t - dots[i - 1].t > gap) close();
    run.push(d);
  });
  close();
  return { line, area, dots, max };
}

/** The reading nearest to a horizontal position of the drawing. */
export function nearestDot(dots: SparkDot[], x: number): SparkDot | null {
  let best: SparkDot | null = null;
  for (const d of dots) if (!best || Math.abs(d.x - x) < Math.abs(best.x - x)) best = d;
  return best;
}

/** The line in words, for someone who cannot see it. */
export function sparkSummary(what: string, points: SparkPoint[], format: (v: number) => string): string {
  if (!points.length) return `${what}: no readings yet.`;
  const values = points.map(p => p.v);
  return `${what} over the last hour: now ${format(values[values.length - 1])}, highest ${format(Math.max(...values))}, lowest ${format(Math.min(...values))}.`;
}
