// The network map: the one 3D view every page shares. An area is a network,
// a shape is a machine, a line is a firewall rule. What goes where is worked
// out in map.ts; this file only draws it and reports what was clicked.
import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show, untrack } from 'solid-js';
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { ArrowRight } from 'lucide-solid';
import type { ZoneInfo } from './topology';
import { SCHEME_INFO, zoneColor } from './schemes';
import { cfg, scheme, status } from './store';
import { upstreamCaption, upstreamMark, upstreamSentence, upstreams } from './upstreams';
import type { Rule } from './policy';
import { connectionCurve } from './topologyGeometry';
import { ANY_RADIUS, NODE_BASE, NODE_TOP, areaCaption, areaLabelPoint, connectionEnds, mapLayout, nodeShape, nodeStatus, ruleDestination, ruleLines, ruleSource, ruleTouches, type MapNode, type NodeShape } from './map';
import { kindName } from './devices';

/** A predicted connection to point out: the rule that decides it, or none for the default block. */
export type Trace = { source: string; destination: string; rule?: string };

/** The solid for a machine's shape, standing on the ground. */
function solid(shape: NodeShape): THREE.BufferGeometry {
  switch (shape.form) {
    case 'cylinder': return new THREE.CylinderGeometry(shape.w / 2, shape.w / 2, shape.h, 20);
    case 'hexagon': return new THREE.CylinderGeometry(shape.w / 2, shape.w / 2, shape.h, 6);
    case 'sphere': return new THREE.SphereGeometry(shape.w / 2, 16, 12);
    case 'gem': return new THREE.OctahedronGeometry(shape.w / 2);
    default: return new THREE.BoxGeometry(shape.w, shape.h, shape.d);
  }
}
type Point = { x: number; y: number; visible: boolean };

export default function NetworkMap(props: {
  zones: ZoneInfo[];
  nodes: MapNode[];
  rules: Rule[];
  routerName: string;
  /** The selected endpoint: a machine's node id, or `zone:<name>`. */
  selected: string | null;
  selectedRule?: string | null;
  /** A rule is being drawn from the selection: the next click picks its destination. */
  connecting?: boolean;
  trace?: Trace | null;
  /** Change to send the camera home. */
  reset: number;
  caption?: string;
  /** Show "any network" as something to select, even when no rule uses it. */
  offerAny?: boolean;
  onEndpoint: (id: string) => void;
  onRule?: (rule: Rule) => void;
  /** Something was dropped from a tray onto the map, possibly onto an endpoint. */
  onDrop?: (kind: string, destination?: string) => void;
  registerDrop?: (drop: (kind: string, x: number, y: number) => void) => void;
}) {
  let root!: HTMLDivElement, canvasHost!: HTMLDivElement;
  let scene: THREE.Scene, camera: THREE.PerspectiveCamera, renderer: THREE.WebGLRenderer | undefined, controls: OrbitControls, resize: ResizeObserver | undefined;
  let objects: THREE.Group;
  let pickable: THREE.Object3D[] = [], hoverable: THREE.Object3D[] = [];
  let raf = 0, version = 0, lastView = '', lastDrawn = 0;
  /** The administrator has moved the camera. From then on it is theirs: only the reset button moves it again. */
  let moved = false;
  const [ready, setReady] = createSignal(false), [failed, setFailed] = createSignal(false), [dragging, setDragging] = createSignal(false);
  const [screen, setScreen] = createSignal<Record<string, Point>>({});
  const [hover, setHover] = createSignal<{ id: string; x: number; y: number } | null>(null);

  const layout = createMemo(() => mapLayout(props.zones, props.nodes));
  const lines = createMemo(() => ruleLines(props.rules, layout()));
  // Every colour on the map comes from the colour scheme in use, and the map is redrawn when that changes.
  const look = () => SCHEME_INFO[scheme()].map;
  const colorOf = (zone: string) => zoneColor(Math.max(0, props.zones.findIndex(z => z.name === zone)), scheme());
  const showAny = () => !!props.offerAny || props.rules.some(r => r.source === 'Any' || r.destination === 'Any');
  const node = (id: string | null | undefined) => (id ? props.nodes.find(n => n.id === id) : undefined);
  const tracedRule = () => (props.trace?.rule ? props.rules.find(r => r.id === props.trace!.rule) : undefined);
  /** How much a rule's line stands out: the selected or traced rule most, rules about the selection next. */
  function emphasis(r: Rule): 'strong' | 'normal' | 'faint' {
    if (props.selectedRule === r.id || tracedRule()?.id === r.id) return 'strong';
    if (props.trace || props.selectedRule) return 'faint';
    if (props.selected) return ruleTouches(r, props.selected, props.nodes) ? 'strong' : 'faint';
    return 'normal';
  }
  /** Machines whose names stay written on the map: the selected one and those a rule names. */
  const labelled = createMemo(() => {
    const ids = new Set<string>();
    for (const r of props.rules) for (const id of [ruleSource(r), ruleDestination(r)]) if (layout().nodes[id]) ids.add(id);
    if (props.selected && layout().nodes[props.selected]) ids.add(props.selected);
    return props.nodes.filter(n => ids.has(n.id));
  });

  /** Put the camera where the whole map is in view, between the caption above and the legend below. */
  function goHome() {
    if (!camera || !root.clientWidth || !root.clientHeight) return;
    const b = layout().bounds;
    // The ground's corners, and the same corners at the height of what stands on it.
    const corners = [[b.minX, b.minZ], [b.maxX, b.minZ], [b.minX, b.maxZ], [b.maxX, b.maxZ]].flatMap(([x, z]) => [new THREE.Vector3(x, 0, z), new THREE.Vector3(x, 1.3, z)]);
    const from = new THREE.Vector3(0, 0.66, 0.75).normalize();
    const target = new THREE.Vector3((b.minX + b.maxX) / 2, 0, (b.minZ + b.maxZ) / 2);
    const t = Math.tan((camera.fov / 2) * Math.PI / 180);
    let distance = 20;
    for (let i = 0; i < 10; i++) {
      camera.position.copy(target).addScaledVector(from, distance); camera.lookAt(target); camera.updateMatrixWorld();
      let width = 0, low = Infinity, high = -Infinity;
      for (const c of corners) { const v = c.clone().project(camera); width = Math.max(width, Math.abs(v.x)); low = Math.min(low, v.y); high = Math.max(high, v.y); }
      // What is nearer the camera sits lower on the screen, so sliding the aim forward lifts everything.
      target.z -= ((high + low) / 2 - 0.04) * distance * t / from.y;
      distance = Math.max(9, distance * Math.max(width / 0.9, (high - low) / 1.5));
    }
    camera.position.copy(target).addScaledVector(from, distance);
    controls.target.copy(target);
    controls.maxDistance = distance * 2.6;
    controls.update();
    version++;
  }

  function clear() {
    if (!objects) return;
    objects.traverse(o => {
      if (o instanceof THREE.Mesh || o instanceof THREE.Line) {
        o.geometry.dispose();
        (Array.isArray(o.material) ? o.material : [o.material]).forEach(m => m.dispose());
      }
    });
    objects.clear();
    pickable = []; hoverable = [];
  }

  function pointerRay(x: number, y: number) {
    const rect = root.getBoundingClientRect();
    const ray = new THREE.Raycaster();
    ray.setFromCamera(new THREE.Vector2(((x - rect.left) / rect.width) * 2 - 1, -((y - rect.top) / rect.height) * 2 + 1), camera);
    return ray;
  }
  /** The endpoint under a point of the window: the nearest machine, else the area behind it. */
  const endpointAt = (x: number, y: number): string | undefined => pointerRay(x, y).intersectObjects(pickable)[0]?.object.userData.endpoint;

  onMount(() => {
    scene = new THREE.Scene();
    camera = new THREE.PerspectiveCamera(42, 1, 0.1, 400); camera.position.set(0, 15, 17);
    try { renderer = new THREE.WebGLRenderer({ antialias: true }); } catch { setFailed(true); return; }
    const gl = renderer;
    gl.setPixelRatio(Math.min(devicePixelRatio, 2)); canvasHost.appendChild(gl.domElement);
    gl.domElement.setAttribute('aria-label', 'Network map. Drag to orbit, scroll to zoom. Networks can also be selected with the buttons on the map; devices and rules are listed in the tables on this page.');
    controls = new OrbitControls(camera, gl.domElement); controls.enableDamping = true; controls.minDistance = 6; controls.maxPolarAngle = Math.PI / 2.3;
    controls.addEventListener('start', () => { moved = true; });
    const ambient = new THREE.AmbientLight('#ffffff', 2.5); scene.add(ambient);
    const light = new THREE.DirectionalLight('#ffffff', 3); light.position.set(3, 12, 5); scene.add(light);
    // The ground, the light and the grid take the scheme's colours, now and whenever it is changed.
    let grid: THREE.GridHelper | undefined;
    createEffect(() => {
      const c = look();
      scene.background = new THREE.Color(c.background); ambient.color.set(c.ambient); light.color.set(c.sun);
      if (grid) { scene.remove(grid); grid.geometry.dispose(); (grid.material as THREE.Material).dispose(); }
      grid = new THREE.GridHelper(160, 160, c.gridMajor, c.gridMinor); grid.position.y = -0.06; scene.add(grid);
    });
    objects = new THREE.Group(); scene.add(objects);

    let framed = false;
    resize = new ResizeObserver(() => {
      if (!root.clientWidth || !root.clientHeight) return;
      camera.aspect = root.clientWidth / root.clientHeight; camera.updateProjectionMatrix();
      gl.setSize(root.clientWidth, root.clientHeight);
      if (!framed) { goHome(); framed = true; }
      version++;
    });
    resize.observe(root); setReady(true);

    let press: [number, number] = [0, 0];
    const down = (e: PointerEvent) => { press = [e.clientX, e.clientY]; setHover(null); };
    const up = (e: PointerEvent) => {
      if (e.button !== 0 || Math.hypot(e.clientX - press[0], e.clientY - press[1]) > 4) return;
      const id = endpointAt(e.clientX, e.clientY);
      if (id) props.onEndpoint(id);
    };
    const move = (e: PointerEvent) => {
      if (e.buttons) return;
      const hit = pointerRay(e.clientX, e.clientY).intersectObjects(hoverable)[0]?.object.userData.hover as string | undefined;
      const rect = root.getBoundingClientRect();
      gl.domElement.style.cursor = hit && hit !== 'router' ? 'pointer' : '';
      setHover(hit ? { id: hit, x: e.clientX - rect.left, y: e.clientY - rect.top } : null);
    };
    const leave = () => setHover(null);
    gl.domElement.addEventListener('pointerdown', down); gl.domElement.addEventListener('pointerup', up);
    gl.domElement.addEventListener('pointermove', move); gl.domElement.addEventListener('pointerleave', leave);
    onCleanup(() => {
      gl.domElement.removeEventListener('pointerdown', down); gl.domElement.removeEventListener('pointerup', up);
      gl.domElement.removeEventListener('pointermove', move); gl.domElement.removeEventListener('pointerleave', leave);
    });

    function tick(time = 0) {
      raf = requestAnimationFrame(tick);
      controls.update();
      // Nothing moved and nothing changed: the last frame still stands. It is drawn again now and
      // then all the same, because a browser may throw a still picture away while the tab is hidden.
      const view = `${version}|${camera.position.toArray().map(v => v.toFixed(3)).join(',')}|${controls.target.toArray().map(v => v.toFixed(3)).join(',')}`;
      if (view === lastView && time - lastDrawn < 500) return;
      lastView = view; lastDrawn = time;
      gl.render(scene, camera);
      const entries: Record<string, Point> = {};
      const project = (id: string, p: number[]) => {
        const v = new THREE.Vector3(p[0], p[1], p[2]).project(camera);
        entries[id] = { x: ((v.x + 1) / 2) * root.clientWidth, y: ((1 - v.y) / 2) * root.clientHeight, visible: v.z < 1 && Math.abs(v.x) < 0.97 && Math.abs(v.y) < 0.97 };
      };
      const l = layout();
      for (const a of Object.values(l.areas)) project(`zone:${a.zone}`, areaLabelPoint(a));
      project('zone:Any', [0, 0, ANY_RADIUS]);
      project('router', [0, 1.05, 0]);
      for (const n of labelled()) { const p = l.nodes[n.id]; if (p) project(n.id, [p[0], (l.tops[n.id] ?? NODE_TOP) + 0.25, p[2]]); }
      for (const line of lines()) project(`rule:${line.rule.id}`, connectionCurve(line.a, line.b, line.lane).getPoint(0.5).toArray());
      setScreen(entries);
    }
    tick();
  });

  // The camera is framed on the whole map when it first appears and when the
  // reset button is pressed. While nobody has moved it, it also follows the map
  // as the ground it covers grows or shrinks. It never moves for any other
  // reason: the device list refreshes every few seconds, and a view someone
  // has chosen has to stay where they put it.
  const extent = createMemo(() => JSON.stringify(layout().bounds));
  createEffect(on(() => [ready(), props.reset] as const, ([isReady]) => {
    if (!isReady) return;
    moved = false;
    untrack(goHome);
  }));
  createEffect(on(extent, () => {
    if (ready() && !moved) untrack(goHome);
  }, { defer: true }));

  // Redraw whenever what is shown, or what is picked out, changes.
  createEffect(() => {
    if (!ready()) return;
    clear();
    const l = layout();
    const add = <T extends THREE.Object3D>(o: T) => { objects.add(o); return o; };

    for (const a of Object.values(l.areas)) {
      const id = `zone:${a.zone}`, color = colorOf(a.zone);
      const lit = props.selected === id || (!!props.trace && [props.trace.source, props.trace.destination].includes(a.zone));
      const ground = add(new THREE.Mesh(new THREE.PlaneGeometry(a.w, a.d), new THREE.MeshBasicMaterial({ color, transparent: true, opacity: lit ? 0.3 : 0.13, side: THREE.DoubleSide, depthWrite: false })));
      ground.rotation.x = -Math.PI / 2; ground.position.set(a.x, 0, a.z); ground.userData.endpoint = id; pickable.push(ground);
      const w = a.w / 2, d = a.d / 2;
      const border = add(new THREE.LineLoop(new THREE.BufferGeometry().setFromPoints([new THREE.Vector3(-w, 0, -d), new THREE.Vector3(w, 0, -d), new THREE.Vector3(w, 0, d), new THREE.Vector3(-w, 0, d)]), new THREE.LineBasicMaterial({ color, transparent: true, opacity: lit ? 1 : 0.6 })));
      border.position.set(a.x, 0.01, a.z);
    }

    if (showAny()) {
      const lit = props.selected === 'zone:Any';
      const ring = add(new THREE.Mesh(new THREE.RingGeometry(ANY_RADIUS - 0.22, ANY_RADIUS + 0.22, 64), new THREE.MeshBasicMaterial({ color: look().ring, transparent: true, opacity: lit ? 0.5 : 0.16, side: THREE.DoubleSide, depthWrite: false })));
      ring.rotation.x = -Math.PI / 2; ring.position.y = 0.02; ring.userData.endpoint = 'zone:Any'; pickable.push(ring);
    }

    // The router: the one machine every network meets at.
    const router = add(new THREE.Mesh(new THREE.CylinderGeometry(0.95, 0.95, 0.6, 6), new THREE.MeshStandardMaterial({ color: look().device, metalness: 0.35, roughness: 0.45 })));
    router.position.set(0, 0.33, 0); router.userData.hover = 'router'; hoverable.push(router);

    for (const n of props.nodes) {
      const p = l.nodes[n.id];
      if (!p) continue;
      const color = new THREE.Color(colorOf(n.zone)), picked = props.selected === n.id;
      const shape = nodeShape(n.type), box = solid(shape);
      // Solid: online. A faint outline: seen before, not there now. Greyed: configured, never observed.
      const material = n.state === 'offline'
        ? new THREE.MeshStandardMaterial({ color, transparent: true, opacity: picked ? 0.5 : 0.2, depthWrite: false })
        : new THREE.MeshStandardMaterial({ color: n.state === 'unseen' ? color.clone().lerp(new THREE.Color(look().unseen), 0.7) : color, emissive: picked ? look().picked : '#000000', roughness: 0.5 });
      const mesh = add(new THREE.Mesh(box, material));
      mesh.position.set(p[0], NODE_BASE + shape.h / 2, p[2]); mesh.userData.endpoint = n.id; mesh.userData.hover = n.id;
      if (picked) mesh.scale.setScalar(1.2);
      pickable.push(mesh); hoverable.push(mesh);
      if (n.state === 'offline') {
        const outline = add(new THREE.LineSegments(new THREE.EdgesGeometry(box), new THREE.LineBasicMaterial({ color, transparent: true, opacity: 0.75 })));
        outline.position.copy(mesh.position); outline.scale.copy(mesh.scale);
      }
      if (picked) {
        const mark = add(new THREE.Mesh(new THREE.RingGeometry(0.62, 0.7, 40), new THREE.MeshBasicMaterial({ color: look().mark, side: THREE.DoubleSide })));
        mark.rotation.x = -Math.PI / 2; mark.position.set(p[0], 0.03, p[2]);
      }
    }

    for (const line of lines()) {
      const r = line.rule, color = r.action === 'Allow' ? look().allow : look().block, weight = emphasis(r);
      const opacity = !r.enabled ? 0.14 : weight === 'strong' ? 1 : weight === 'faint' ? 0.12 : 0.7;
      const curve = connectionCurve(line.a, line.b, line.lane);
      add(new THREE.Line(new THREE.BufferGeometry().setFromPoints(curve.getPoints(48)), new THREE.LineBasicMaterial({ color, transparent: true, opacity })));
      const arrow = add(new THREE.ArrowHelper(curve.getTangent(0.68).normalize(), curve.getPoint(0.68), 0.5, color, 0.28, 0.2));
      for (const part of [arrow.line, arrow.cone]) { const m = part.material as THREE.Material; m.transparent = true; m.opacity = Math.min(1, opacity + 0.2); }
    }

    // A connection no rule allows is still worth pointing at: the default block, dashed.
    const trace = props.trace;
    if (trace && !tracedRule()) {
      const ends = connectionEnds(`zone:${trace.source}`, `zone:${trace.destination}`, l);
      if (ends) {
        const dashed = add(new THREE.Line(new THREE.BufferGeometry().setFromPoints(connectionCurve(ends.a, ends.b, 0).getPoints(64)), new THREE.LineDashedMaterial({ color: look().block, dashSize: 0.3, gapSize: 0.22 })));
        dashed.computeLineDistances();
      }
    }
    // Clicks are matched against these shapes straight away, drawn yet or not.
    objects.updateMatrixWorld(true);
    version++;
  });

  function place(kind: string, x: number, y: number) {
    const rect = root.getBoundingClientRect();
    if (x < rect.left || x > rect.right || y < rect.top || y > rect.bottom) return;
    const label = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-endpoint]');
    props.onDrop?.(kind, (label && root.contains(label) ? label.dataset.endpoint : undefined) || (ready() ? endpointAt(x, y) : undefined));
  }
  onMount(() => props.registerDrop?.(place));
  function drop(e: DragEvent) { e.preventDefault(); setDragging(false); const kind = e.dataTransfer?.getData('application/lignite-host'); if (kind) place(kind, e.clientX, e.clientY); }
  onCleanup(() => {
    cancelAnimationFrame(raf); resize?.disconnect(); controls?.dispose(); clear();
    scene?.traverse(o => { if (o instanceof THREE.Line) { o.geometry.dispose(); (o.material as THREE.Material).dispose(); } });
    renderer?.dispose();
  });

  const at = (id: string) => {
    const p = screen()[id];
    return { left: `${p?.x || 0}px`, top: `${p?.y || 0}px`, visibility: (p?.visible ? 'visible' : 'hidden') as 'visible' | 'hidden' };
  };
  const members = (zone: string) => props.nodes.filter(n => n.zone === zone);
  // The upstream networks in the order they are used, and which one the router is using now.
  const ways = createMemo(() => upstreams(cfg().networks, status()?.interfaces));
  const way = (zone: string) => ways().find(u => u.name === zone);
  const hovered = () => node(hover()?.id);
  const now = () => Date.now() / 1000;

  return (
    <div class="network-map" ref={root} classList={{ 'accepts-drops': !!props.onDrop, 'drop-active': dragging(), connecting: !!props.connecting }}
      onDragOver={e => { if (props.onDrop && e.dataTransfer?.types.includes('application/lignite-host')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; setDragging(true); } }}
      onDragLeave={e => { if (!root.contains(e.relatedTarget as Node)) setDragging(false); }} onDrop={drop}>
      <div ref={canvasHost} class="map-webgl" />
      <Show when={failed()}><div class="webgl-fallback">3D rendering is unavailable in this browser. The tables on this page list the same networks, devices and rules.</div></Show>
      <Show when={ready()}>
        <div class="map-caption">{dragging() ? 'DROP TO CREATE RULE' : props.connecting ? 'CHOOSE A DESTINATION' : props.caption}</div>
        <For each={props.zones}>
          {z => (
            <button class="map-area-label" classList={{ selected: props.selected === `zone:${z.name}`, outside: z.kind !== 'lan', ranked: !!way(z.name) && ways().length > 1 }} data-endpoint={`zone:${z.name}`} style={at(`zone:${z.name}`)} onClick={() => props.onEndpoint(`zone:${z.name}`)}
              aria-label={`Select network ${z.name}${way(z.name) ? `. ${upstreamSentence(way(z.name)!, ways().length)}` : ''}`} title={way(z.name) ? upstreamSentence(way(z.name)!, ways().length) : undefined}>
              <i style={{ background: colorOf(z.name) }} /><strong>{z.name}</strong>
              {/* Where an upstream network stands among several, and whether it is the one in use. */}
              <Show when={way(z.name) && upstreamMark(way(z.name)!, ways().length)}><em class="map-upstream" classList={{ 'in-use': way(z.name)!.inUse, away: way(z.name)!.route === false, tied: way(z.name)!.tied }}>{upstreamMark(way(z.name)!, ways().length)}</em></Show>
              {/* Among several upstream networks the metric is what the label has room for; the rest is in its tooltip. */}
              <small>{way(z.name) && ways().length > 1 ? upstreamCaption(way(z.name)!, ways().length) : [areaCaption(z.kind, members(z.name)), way(z.name) && upstreamCaption(way(z.name)!, ways().length)].filter(Boolean).join(' · ')}</small>
            </button>
          )}
        </For>
        <Show when={showAny()}>
          <button class="map-area-label any" classList={{ selected: props.selected === 'zone:Any' }} data-endpoint="zone:Any" style={at('zone:Any')} onClick={() => props.onEndpoint('zone:Any')} aria-label="Select any network"><strong>ANY NETWORK</strong></button>
        </Show>
        <div class="map-router-label" style={at('router')}>{props.routerName}</div>
        <For each={labelled()}>
          {n => <div class="map-node-label" classList={{ selected: props.selected === n.id }} style={at(n.id)}>{n.name}</div>}
        </For>
        <For each={props.rules}>
          {r => (
            <Show when={screen()[`rule:${r.id}`]}>
              <button class="topology-edge" style={at(`rule:${r.id}`)} classList={{ selected: props.selectedRule === r.id || tracedRule()?.id === r.id, blocked: r.action === 'Block', disabled: !r.enabled, faint: emphasis(r) === 'faint' }}
                onClick={() => props.onRule?.(r)} aria-label={`Rule ${r.name}`}>
                <ArrowRight size={12} /><span class="edge-detail">{r.name} · {r.action} {r.protocol}{r.port === 'Any' ? '' : ` ${r.port}`}</span>
              </button>
            </Show>
          )}
        </For>
        <Show when={hover()}>
          {h => (
            <div class="map-tip" style={{ left: `${h().x}px`, top: `${h().y}px` }}>
              <Show when={hovered()} fallback={<><strong>{props.routerName}</strong><small>This router · every network meets here</small></>}>
                {n => <><strong>{n().name}</strong><Show when={n().type || n().detail}><small>{[n().type ? kindName(n().type) : '', n().detail].filter(Boolean).join(' · ')}</small></Show><small>{[n().address, n().zone].filter(Boolean).join(' · ')}</small><small>{nodeStatus(n(), now())}</small><Show when={n().vendor}><small>{n().vendor}</small></Show></>}
              </Show>
            </div>
          )}
        </Show>
        <div class="map-legend">
          <span><i class="key-online" />Online</span><span><i class="key-offline" />Seen before</span><span><i class="key-unseen" />Not observed</span>
          <span><i class="key-allow" />Allow rule</span><span><i class="key-block" />Block rule</span>
          <Show when={ways().length > 1}><span><em class="map-upstream in-use">1st</em>Upstream in use</span><span><em class="map-upstream">2nd</em>Standing by</span><span><em class="map-upstream away">3rd</em>No route now</span></Show>
          <span class="map-hint">Drag to orbit · scroll to zoom</span>
        </div>
      </Show>
    </div>
  );
}
