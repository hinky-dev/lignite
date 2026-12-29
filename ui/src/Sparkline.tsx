// A small line of one figure over the last hour, for the bottom of a metric
// card. Hovering it reads out the value at that time.
import { createMemo, createSignal, Show } from 'solid-js';
import { nearestDot, sparkShape, sparkSummary, type SparkDot, type SparkPoint } from './spark';

const WIDTH = 300, HEIGHT = 40;
const hourMinute = (t: number) => new Date(t * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });

export default function Sparkline(props: {
  /** What the line shows, for the label read to those who cannot see it. */
  label: string;
  points: SparkPoint[];
  /** The moment at the right edge, in Unix seconds, and how far back the left edge is. */
  end: number;
  span?: number;
  /** What the top of the drawing stands for. Left out: a round number above the highest reading. */
  max?: number;
  /** Readings further apart than this many seconds are not joined. */
  gap?: number;
  format: (value: number) => string;
}) {
  let host!: HTMLDivElement;
  const [at, setAt] = createSignal<SparkDot | null>(null);
  const shape = createMemo(() => sparkShape(props.points, { end: props.end, span: props.span ?? 3600, width: WIDTH, height: HEIGHT, gap: props.gap, max: props.max }));
  const last = () => shape().dots[shape().dots.length - 1];
  const left = (d: SparkDot) => `${(d.x / WIDTH) * 100}%`;
  function move(e: PointerEvent) {
    const rect = host.getBoundingClientRect();
    setAt(rect.width ? nearestDot(shape().dots, ((e.clientX - rect.left) / rect.width) * WIDTH) : null);
  }
  return (
    <div class="spark" ref={host} role="img" aria-label={sparkSummary(props.label, props.points, props.format)} onPointerMove={move} onPointerDown={move} onPointerLeave={() => setAt(null)}>
      <Show when={shape().dots.length} fallback={<span class="spark-empty">The last hour appears here as the router records it</span>}>
        <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" aria-hidden="true">
          <path class="spark-area" d={shape().area} />
          <path class="spark-line" d={shape().line} vector-effect="non-scaling-stroke" />
        </svg>
        <Show when={last()}>{d => <i class="spark-dot" style={{ left: left(d()), top: `${d().y}px` }} />}</Show>
        <Show when={at()}>
          {d => (
            <>
              <i class="spark-rule" style={{ left: left(d()) }} />
              <i class="spark-dot picked" style={{ left: left(d()), top: `${d().y}px` }} />
              <span class="spark-tip" classList={{ right: d().x > WIDTH * 0.7, left: d().x < WIDTH * 0.3 }} style={{ left: left(d()) }}>{hourMinute(d().t)} · {props.format(d().v)}</span>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}
