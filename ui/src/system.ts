// How the dashboard's System card reads the router's load and memory. Pure, so it can be tested.

export type Level = 'ok' | 'warning' | 'serious';
export type Meter = {
  /** Share of the bar to fill, 0 to 1. */
  fraction: number;
  level: Level;
  /** The reading in words, shown beside the bar. */
  figure: string;
  /** Says what the level means; empty when there is nothing to remark on. */
  note: string;
};

const gb = (kb: number) => {
  const value = kb / 1048576;
  return value >= 10 ? `${value.toFixed(0)} GB` : value >= 1 ? `${value.toFixed(1)} GB` : `${Math.round(kb / 1024)} MB`;
};
/** An amount of memory as a figure and its unit, for a card's headline. */
export function memorySize(kb: number): { value: string; unit: string } {
  const [value, unit] = gb(kb).split(' ');
  return { value, unit };
}

const clamp = (n: number) => Math.min(1, Math.max(0, Number.isFinite(n) ? n : 0));

/**
 * Load average against the number of processor cores. A load equal to the
 * core count means every core is busy; above it, work is queueing.
 */
export function loadMeter(load: number, cores: number): Meter {
  const perCore = load / Math.max(1, cores);
  const level: Level = perCore > 1 ? 'serious' : perCore >= 0.7 ? 'warning' : 'ok';
  return {
    fraction: clamp(perCore),
    level,
    figure: `${load.toFixed(2)} of ${cores} ${cores === 1 ? 'core' : 'cores'}`,
    note: level === 'serious' ? 'Overloaded: work is queueing' : level === 'warning' ? 'Busy' : '',
  };
}

/** Memory in use: the total less what the kernel says programs could still get. */
export function memoryMeter(totalKb: number, availableKb: number): Meter {
  const used = Math.max(0, totalKb - availableKb);
  const fraction = totalKb > 0 ? clamp(used / totalKb) : 0;
  const level: Level = fraction >= 0.92 ? 'serious' : fraction >= 0.8 ? 'warning' : 'ok';
  return {
    fraction,
    level,
    figure: totalKb > 0 ? `${gb(used)} of ${gb(totalKb)} · ${Math.round(fraction * 100)}%` : '—',
    note: level === 'serious' ? 'Nearly full' : level === 'warning' ? 'Running high' : '',
  };
}

/** Swap in use. Any steady use means memory ran short at some point; a lot of it slows the router. */
export function swapMeter(totalKb: number, freeKb: number): Meter | null {
  if (totalKb <= 0) return null;
  const used = Math.max(0, totalKb - freeKb);
  const fraction = clamp(used / totalKb);
  const level: Level = fraction >= 0.5 ? 'serious' : fraction >= 0.1 ? 'warning' : 'ok';
  return {
    fraction,
    level,
    figure: `${gb(used)} of ${gb(totalKb)} · ${Math.round(fraction * 100)}%`,
    note: level === 'serious' ? 'Heavy use: memory is short' : level === 'warning' ? 'In use: memory has run short' : '',
  };
}
