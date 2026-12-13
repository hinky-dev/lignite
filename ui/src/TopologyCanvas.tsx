import { batch, createEffect, createMemo, createSignal, For, onCleanup, onMount } from 'solid-js';
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { Globe, Monitor, Shield, ArrowRight } from 'lucide-solid';
import { regionAt, zoneLayout, zoneColor, layoutExtent, layoutFrame, type Host, type ZoneInfo, type Position } from './topology';
import type { Rule } from './policy';
import { endpointAnchor, connectionCurve } from './topologyGeometry';

type Item = { id: string; name: string; position: Position; zone: string; address: string; isZone: boolean };

export default function TopologyCanvas(props: {
  zones: ZoneInfo[];
  hosts: Host[];
  rules: Rule[];
  selected: string | null;
  selectedRule: string | null;
  connecting: boolean;
  reset: number;
  onEndpoint: (id: string) => void;
  onRule: (r: Rule) => void;
  onDrop: (kind: string, p: Position, destination?: string) => void;
  onMove: (id: string, p: Position) => void;
  registerDrop: (fn: (kind: string, x: number, y: number) => void) => void;
}) {
  let root!: HTMLDivElement, canvasHost!: HTMLDivElement;
  let scene: THREE.Scene, camera: THREE.PerspectiveCamera, renderer: THREE.WebGLRenderer, controls: OrbitControls, resize: ResizeObserver;
  let objects: THREE.Group;
  let raf = 0;
  const [ready, setReady] = createSignal(false), [dragging, setDragging] = createSignal(false), [screen, setScreen] = createSignal<Record<string, { x: number; y: number; visible: boolean }>>({});
  const layout = createMemo(() => zoneLayout(props.zones.map(z => z.name)));
  const extent = createMemo(() => layoutExtent(layout()));
  const kindOf = (zone: string) => props.zones.find(z => z.name === zone)?.kind;
  const colorOf = (zone: string) => zoneColor(Math.max(0, props.zones.findIndex(z => z.name === zone)));
  const zoneCaption = (zone: string) => (zone === 'Any' ? 'All zones' : kindOf(zone) === 'wan' ? 'Outside network' : kindOf(zone) === 'vpn' ? 'VPN tunnel' : 'Network region');
  const items = (): Item[] => [
    ...Object.entries(layout()).map(([z, p]) => ({ id: `zone:${z}`, name: z === 'Any' ? 'Any network' : z, position: p, zone: z, address: zoneCaption(z), isZone: true })),
    ...props.hosts.map(h => ({ id: h.id, name: h.name, position: h.position, zone: h.zone, address: h.address, isZone: false })),
  ];
  const [moving, setMoving] = createSignal<{ id: string; position: Position } | null>(null);
  let cancelNodeDrag: (() => void) | undefined;
  const point = (id: string) => (moving()?.id === id ? moving()!.position : items().find(i => i.id === id)?.position);
  const anchor = (id: string) => { const p = point(id); return p ? endpointAnchor(id, p) : undefined; };
  /** Camera height and distance that keep every region in view. */
  const frame = createMemo(() => layoutFrame(layout()));
  function goHome() {
    const scale = (frame().half / 9) * (camera.aspect < 1.2 ? 1.4 : 1);
    camera.position.set(frame().center, 15 * scale, 17 * scale);
    controls.target.set(frame().center, 0, 0);
  }

  function startNodeDrag(e: PointerEvent, id: string) {
    if (e.button !== 0 || !ready()) return;
    e.preventDefault(); e.stopPropagation(); cancelNodeDrag?.();
    const target = e.currentTarget as HTMLElement, initial = items().find(i => i.id === id)!.position;
    const startX = e.clientX, startY = e.clientY;
    let didMove = false, position = initial, animation = 0;
    // The marker floats above its mesh; intersect that height to keep it under the pointer.
    const plane = new THREE.Plane(new THREE.Vector3(0, 1, 0), -(initial[1] + 0.7));
    function projected(x: number, y: number) {
      const rect = root.getBoundingClientRect();
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(((x - rect.left) / rect.width) * 2 - 1, -((y - rect.top) / rect.height) * 2 + 1), camera);
      const hit = new THREE.Vector3();
      return ray.ray.intersectPlane(plane, hit) ? hit : null;
    }
    const origin = projected(startX, startY);
    if (!origin) return;
    controls.enabled = false; target.setPointerCapture(e.pointerId); root.classList.add('node-moving');
    function update(event: PointerEvent) {
      if (event.pointerId !== e.pointerId) return;
      if (!didMove && Math.hypot(event.clientX - startX, event.clientY - startY) < 3) return;
      const hit = projected(event.clientX, event.clientY);
      if (!hit) return;
      didMove = true;
      position = [initial[0] + hit.x - origin!.x, initial[1], initial[2] + hit.z - origin!.z];
      if (!animation) animation = requestAnimationFrame(() => { animation = 0; setMoving({ id, position }); });
    }
    function clean() {
      cancelAnimationFrame(animation);
      window.removeEventListener('pointermove', update); window.removeEventListener('pointerup', finish); window.removeEventListener('pointercancel', cancel); window.removeEventListener('blur', cancel);
      if (target.hasPointerCapture(e.pointerId)) target.releasePointerCapture(e.pointerId);
      controls.enabled = true; root.classList.remove('node-moving'); cancelNodeDrag = undefined;
    }
    function cancel() { clean(); setMoving(null); }
    function finish(event: PointerEvent) {
      if (event.pointerId !== e.pointerId) return;
      update(event); clean();
      batch(() => { if (didMove) props.onMove(id, position); setMoving(null); });
      if (!didMove) props.onEndpoint(id);
    }
    window.addEventListener('pointermove', update); window.addEventListener('pointerup', finish); window.addEventListener('pointercancel', cancel); window.addEventListener('blur', cancel);
    cancelNodeDrag = cancel;
  }

  const source = (r: Rule) => r.sourceHost || `zone:${r.source}`;
  const target = (r: Rule) => r.destinationHost || `zone:${r.destination}`;

  function clear() {
    if (!objects) return;
    objects.traverse(o => {
      if (o instanceof THREE.Mesh || o instanceof THREE.Line) {
        o.geometry.dispose();
        (Array.isArray(o.material) ? o.material : [o.material]).forEach(m => m.dispose());
      }
    });
    objects.clear();
  }

  onMount(() => {
    scene = new THREE.Scene(); scene.background = new THREE.Color('#151d1b');
    camera = new THREE.PerspectiveCamera(42, 1, 0.1, 200); camera.position.set(0, 15, 17); camera.lookAt(0, 0, 0);
    try { renderer = new THREE.WebGLRenderer({ antialias: true }); } catch { return; }
    renderer.setPixelRatio(Math.min(devicePixelRatio, 2)); canvasHost.appendChild(renderer.domElement);
    controls = new OrbitControls(camera, renderer.domElement); controls.enableDamping = true; controls.minDistance = 12; controls.maxDistance = 110; controls.maxPolarAngle = Math.PI / 2.6;
    scene.add(new THREE.AmbientLight('#d7e6da', 2.5));
    const light = new THREE.DirectionalLight('#fff2d8', 3); light.position.set(3, 12, 5); scene.add(light);
    const grid = new THREE.GridHelper(96, 96, '#34473c', '#23382c'); grid.position.y = -0.5; scene.add(grid);
    objects = new THREE.Group(); scene.add(objects);
    let framed = false;
    resize = new ResizeObserver(() => {
      if (!root.clientWidth || !root.clientHeight) return;
      const narrow = camera.aspect < 1.2;
      camera.aspect = root.clientWidth / root.clientHeight; camera.updateProjectionMatrix();
      if (!framed || narrow !== camera.aspect < 1.2) { goHome(); framed = true; }
      renderer.setSize(root.clientWidth, root.clientHeight);
    });
    resize.observe(root); setReady(true);
    let press: [number, number] = [0, 0];
    const down = (e: PointerEvent) => { press = [e.clientX, e.clientY]; };
    const up = (e: PointerEvent) => {
      if (e.button !== 0 || Math.hypot(e.clientX - press[0], e.clientY - press[1]) > 4) return;
      const rect = root.getBoundingClientRect();
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(((e.clientX - rect.left) / rect.width) * 2 - 1, -((e.clientY - rect.top) / rect.height) * 2 + 1), camera);
      const hit = ray.intersectObjects(objects.children).find(h => h.object.userData.endpoint);
      if (hit) props.onEndpoint(hit.object.userData.endpoint);
    };
    renderer.domElement.addEventListener('pointerdown', down); renderer.domElement.addEventListener('pointerup', up);
    onCleanup(() => { renderer.domElement.removeEventListener('pointerdown', down); renderer.domElement.removeEventListener('pointerup', up); });
    function tick() {
      raf = requestAnimationFrame(tick); controls.update(); renderer.render(scene, camera);
      const entries: Record<string, { x: number; y: number; visible: boolean }> = {};
      function project(id: string, p: number[]) {
        const v = new THREE.Vector3(p[0], p[1], p[2]).project(camera);
        entries[id] = { x: ((v.x + 1) / 2) * root.clientWidth, y: ((1 - v.y) / 2) * root.clientHeight, visible: v.z < 1 && Math.abs(v.x) < 0.95 && Math.abs(v.y) < 0.95 };
      }
      items().forEach(i => project(i.id, anchor(i.id)!));
      const pairs: Record<string, number> = {};
      props.rules.forEach(r => {
        const a = anchor(source(r)), b = anchor(target(r));
        if (!a || !b) return;
        const key = [source(r), target(r)].sort().join('/');
        const offset = pairs[key] || 0; pairs[key] = offset + 1;
        project(`rule:${r.id}`, connectionCurve(a, b, offset).getPoint(0.5).toArray());
      });
      setScreen(entries);
    }
    tick();
  });

  // Reset the camera on request and whenever the set of regions grows or shrinks.
  createEffect(() => {
    if (!ready()) return;
    props.reset; frame();
    goHome();
  });

  createEffect(() => {
    if (!ready()) return;
    clear();
    for (const i of items()) {
      const color = colorOf(i.zone);
      if (i.isZone) {
        if (i.zone === 'Any') continue;
        const region = new THREE.Mesh(new THREE.PlaneGeometry(8, 6), new THREE.MeshBasicMaterial({ color, transparent: true, opacity: props.selected === i.id ? 0.27 : 0.12, side: THREE.DoubleSide, depthWrite: false }));
        region.rotation.x = -Math.PI / 2; region.position.set(i.position[0], -0.3, i.position[2]); region.userData.endpoint = i.id; objects.add(region);
        const border = new THREE.LineLoop(new THREE.BufferGeometry().setFromPoints([new THREE.Vector3(-4, 0, -3), new THREE.Vector3(4, 0, -3), new THREE.Vector3(4, 0, 3), new THREE.Vector3(-4, 0, 3)]), new THREE.LineBasicMaterial({ color, transparent: true, opacity: 0.6 }));
        border.position.set(i.position[0], -0.28, i.position[2]); objects.add(border);
        continue;
      }
      const p = point(i.id)!;
      const mesh = new THREE.Mesh(new THREE.BoxGeometry(0.8, 0.5, 0.8), new THREE.MeshStandardMaterial({ color, emissive: i.id === props.selected ? '#354831' : '#000000', roughness: 0.5 }));
      mesh.position.set(...p); mesh.userData.endpoint = i.id; objects.add(mesh);
      // Membership remains explicit even when a host is visually moved to another region.
      const c = layout()[i.zone];
      if (c && regionAt(p, layout()) !== i.zone) {
        const tether = new THREE.Line(new THREE.BufferGeometry().setFromPoints([new THREE.Vector3(...p), new THREE.Vector3(c[0], 0, c[2])]), new THREE.LineDashedMaterial({ color, transparent: true, opacity: 0.5, dashSize: 0.18, gapSize: 0.18 }));
        tether.computeLineDistances(); objects.add(tether);
      }
    }
    const pairs: Record<string, number> = {};
    for (const r of props.rules) {
      const a = anchor(source(r)), b = anchor(target(r));
      if (!a || !b) continue;
      const key = [source(r), target(r)].sort().join('/');
      const offset = pairs[key] || 0; pairs[key] = offset + 1;
      const curve = connectionCurve(a, b, offset);
      const material = new THREE.LineBasicMaterial({ color: r.action === 'Allow' ? '#9bc588' : '#dd877b', transparent: true, opacity: !r.enabled ? 0.15 : props.selectedRule === r.id ? 1 : 0.45 });
      objects.add(new THREE.Line(new THREE.BufferGeometry().setFromPoints(curve.getPoints(50)), material));
      const direction = curve.getTangent(0.68).normalize();
      objects.add(new THREE.ArrowHelper(direction, curve.getPoint(0.68), 0.55, r.action === 'Allow' ? 0x9bc588 : 0xdd877b, 0.3, 0.22));
    }
  });

  function place(data: string, x: number, y: number) {
    const rect = root.getBoundingClientRect();
    if (x < rect.left || x > rect.right || y < rect.top || y > rect.bottom) return;
    const maxX = extent() - 1, clampX = (v: number) => Math.max(-maxX, Math.min(maxX, v)), clampZ = (v: number) => Math.max(-6.5, Math.min(6.5, v));
    let p: Position = [0, 0.4, 0];
    if (ready()) {
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(((x - rect.left) / rect.width) * 2 - 1, -((y - rect.top) / rect.height) * 2 + 1), camera);
      const v = new THREE.Vector3();
      if (ray.ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), v)) p = [clampX(v.x), 0.4, clampZ(v.z)];
    }
    if (['external', 'internal'].includes(data)) {
      // Hit the visible marker first, then the underlying Three.js node geometry.
      const element = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-endpoint]');
      let destination = element && root.contains(element) ? element.dataset.endpoint : undefined;
      if (!destination && ready()) {
        const ray = new THREE.Raycaster();
        ray.setFromCamera(new THREE.Vector2(((x - rect.left) / rect.width) * 2 - 1, -((y - rect.top) / rect.height) * 2 + 1), camera);
        destination = ray.intersectObjects(objects.children).find(hit => hit.object.userData.endpoint)?.object.userData.endpoint;
      }
      if (destination) { const t = point(destination); if (t) p = [clampX(t[0] - 2), 0.4, clampZ(t[2] + 1.5)]; }
      props.onDrop(data, p, destination);
    }
  }
  onMount(() => props.registerDrop(place));
  function drop(e: DragEvent) { e.preventDefault(); setDragging(false); const data = e.dataTransfer?.getData('application/lignite-host'); if (data) place(data, e.clientX, e.clientY); }
  onCleanup(() => {
    cancelNodeDrag?.(); cancelAnimationFrame(raf); resize?.disconnect(); controls?.dispose(); clear();
    scene?.traverse(o => { if (o instanceof THREE.Line) { o.geometry.dispose(); (o.material as THREE.Material).dispose(); } });
    renderer?.dispose();
  });
  const style = (id: string, index: number) =>
    ready()
      ? { left: `${screen()[id]?.x || 0}px`, top: `${screen()[id]?.y || 0}px`, visibility: (screen()[id]?.visible ? 'visible' : 'hidden') as 'visible' | 'hidden' }
      : { left: `${18 + (index % 3) * 31}%`, top: `${18 + (Math.floor(index / 3) % 4) * 22}%` };

  return (
    <div class="topology-canvas" ref={root} classList={{ 'drop-active': dragging() }}
      onDragOver={e => { if (e.dataTransfer?.types.includes('application/lignite-host')) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy'; setDragging(true); } }}
      onDragLeave={e => { if (!root.contains(e.relatedTarget as Node)) setDragging(false); }} onDrop={drop}>
      <div ref={canvasHost} class="topology-webgl" />
      <div class="topology-caption">{dragging() ? 'DROP TO CREATE RULE' : props.connecting ? 'CHOOSE A DESTINATION' : 'DRAG HOSTS · NETWORK MEMBERSHIP STAYS FIXED'}</div>
      <For each={items()}>
        {(i, index) => (
          <button class="topology-node" classList={{ selected: props.selected === i.id, zone: i.isZone, 'network-region-label': i.isZone, external: kindOf(i.zone) === 'wan', 'connect-target': props.connecting && props.selected !== i.id }}
            data-endpoint={i.id} style={style(i.id, index())} draggable={false}
            onPointerDown={e => { if (!i.isZone) startNodeDrag(e, i.id); }}
            onClick={e => { if (i.isZone || e.detail === 0 || !ready()) props.onEndpoint(i.id); }} aria-label={`Select ${i.name}`}>
            <span>{i.isZone ? <Shield size={13} /> : kindOf(i.zone) === 'wan' ? <Globe size={14} /> : <Monitor size={14} />}<strong>{i.name}</strong></span>
            <small>{i.isZone ? i.address : `${i.address} · ${i.zone}`}</small>
          </button>
        )}
      </For>
      <For each={props.rules}>
        {r => (
          <button class="topology-edge" style={ready() ? style(`rule:${r.id}`, 0) : { display: 'none' }} classList={{ selected: props.selectedRule === r.id, blocked: r.action === 'Block', disabled: !r.enabled }} onClick={() => props.onRule(r)} aria-label={`Edit connection ${r.name}`} title={r.name}>
            <ArrowRight size={12} /><span class="edge-detail">{r.action} · {r.protocol}{r.port === 'Any' ? '' : ` ${r.port}`}</span>
          </button>
        )}
      </For>
      <div class="topology-legend"><span class="allow-key" />Allow <span class="block-key" />Block <span>Hover for details · Select to edit</span></div>
    </div>
  );
}
