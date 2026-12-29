// The router's own case in 3D, with its sockets on it. What there is and where it goes is worked out in
// ports.ts; this file only draws it and reports what was pointed at. The case is a plain box until a
// computer's own shape is known. A socket with something in it has a plug standing out of it.
import { createEffect, createSignal, onCleanup, onMount, Show, untrack } from 'solid-js';
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { CASE, layoutSockets, panelName, SHELF, spot, type Face, type SocketView } from './ports';
import { SCHEME_INFO } from './schemes';
import { scheme } from './store';

const AMBER = '#e0a458';

/** Words on a small transparent plane, for naming the faces of the case. */
function caption(text: string, color: string) {
  const canvas = document.createElement('canvas'); canvas.width = 512; canvas.height = 96;
  const pen = canvas.getContext('2d')!;
  pen.font = '600 44px "DM Sans Variable", "DM Sans", sans-serif'; pen.textAlign = 'center'; pen.textBaseline = 'middle'; pen.fillStyle = color;
  pen.fillText(text.toUpperCase().split('').join('\u200a'), 256, 50);
  const texture = new THREE.CanvasTexture(canvas); texture.colorSpace = THREE.SRGBColorSpace;
  const sprite = new THREE.Sprite(new THREE.SpriteMaterial({ map: texture, transparent: true, depthWrite: false }));
  sprite.scale.set(3.2, 0.6, 1);
  return sprite;
}

export default function RouterCase(props: { sockets: SocketView[]; selected: string | null; onSelect: (id: string | null) => void }) {
  let root!: HTMLDivElement, host!: HTMLDivElement;
  let scene: THREE.Scene, camera: THREE.PerspectiveCamera, renderer: THREE.WebGLRenderer | undefined, controls: OrbitControls, sockets: THREE.Group;
  let raf = 0, version = 0;
  const pickable: THREE.Object3D[] = [];
  const [ready, setReady] = createSignal(false), [failed, setFailed] = createSignal(false);
  const [hover, setHover] = createSignal<{ id: string; x: number; y: number } | null>(null);
  const look = () => SCHEME_INFO[scheme()].map;
  const hovered = () => props.sockets.find(s => s.id === hover()?.id);

  /** Looks at the case from the front or from behind. */
  function view(side: 'front' | 'back') {
    const z = side === 'front' ? 1 : -1;
    camera.position.set(5.6 * z, 7.4, 15.5 * z); controls.target.set(0, 0.7, side === 'front' ? 1.7 : -0.4); controls.update(); version++;
  }

  onMount(() => {
    scene = new THREE.Scene();
    camera = new THREE.PerspectiveCamera(36, 1, 0.1, 200);
    try { renderer = new THREE.WebGLRenderer({ antialias: true }); } catch { setFailed(true); return; }
    const gl = renderer;
    gl.setPixelRatio(Math.min(devicePixelRatio, 2)); host.appendChild(gl.domElement);
    gl.domElement.setAttribute('aria-label', 'The router’s case with its sockets. Drag to turn it, scroll to zoom. Every socket is also in the list below.');
    controls = new OrbitControls(camera, gl.domElement); controls.enableDamping = true; controls.minDistance = 7; controls.maxDistance = 40; controls.maxPolarAngle = Math.PI / 2.05;
    const ambient = new THREE.AmbientLight('#ffffff', 2.2); scene.add(ambient);
    const sun = new THREE.DirectionalLight('#ffffff', 2.6); sun.position.set(6, 12, 9); scene.add(sun);
    const back = new THREE.DirectionalLight('#ffffff', 1.4); back.position.set(-6, 8, -10); scene.add(back);
    const fixed = new THREE.Group(); scene.add(fixed);
    sockets = new THREE.Group(); scene.add(sockets);
    view('front');

    // The ground, the case and the names of its faces: redrawn only when the colour scheme changes.
    createEffect(() => {
      const c = look();
      scene.background = new THREE.Color(c.background); ambient.color.set(c.ambient); sun.color.set(c.sun); back.color.set(c.sun);
      for (const o of [...fixed.children]) { fixed.remove(o); o.traverse(x => { const m = x as THREE.Mesh; m.geometry?.dispose(); const mat = m.material as THREE.Material | THREE.Material[] | undefined; (Array.isArray(mat) ? mat : mat ? [mat] : []).forEach(y => y.dispose()); }); }
      const grid = new THREE.GridHelper(80, 80, c.gridMajor, c.gridMinor); grid.position.y = -0.02; fixed.add(grid);
      const body = new THREE.Color(c.device).lerp(new THREE.Color(c.background), 0.9);
      const box = new THREE.Mesh(new THREE.BoxGeometry(CASE.w, CASE.h, CASE.d), new THREE.MeshStandardMaterial({ color: body, metalness: 0.2, roughness: 0.7 }));
      box.position.y = CASE.h / 2; fixed.add(box);
      const edges = new THREE.LineSegments(new THREE.EdgesGeometry(box.geometry), new THREE.LineBasicMaterial({ color: c.ring, transparent: true, opacity: 0.45 }));
      edges.position.copy(box.position); fixed.add(edges);
      // The shelf: a marked patch of ground where sockets wait until someone says which face they are on.
      const z = CASE.d / 2 + SHELF.gap + SHELF.depth / 2;
      const shelf = new THREE.Mesh(new THREE.PlaneGeometry(CASE.w, SHELF.depth), new THREE.MeshBasicMaterial({ color: c.ring, transparent: true, opacity: 0.07, side: THREE.DoubleSide, depthWrite: false }));
      shelf.rotation.x = -Math.PI / 2; shelf.position.set(0, 0.01, z); shelf.name = 'shelf'; fixed.add(shelf);
      const rim = new THREE.LineLoop(new THREE.BufferGeometry().setFromPoints([[-1, -1], [1, -1], [1, 1], [-1, 1]].map(([x, y]) => new THREE.Vector3((x * CASE.w) / 2, 0.02, z + (y * SHELF.depth) / 2))), new THREE.LineDashedMaterial({ color: c.ring, transparent: true, opacity: 0.5, dashSize: 0.22, gapSize: 0.16 }));
      rim.computeLineDistances(); rim.name = 'shelf'; fixed.add(rim);
      const names: Array<[Face, [number, number, number]]> = [['front', [0, CASE.h + 0.45, CASE.d / 2 + 0.05]], ['back', [0, CASE.h + 0.45, -CASE.d / 2 - 0.05]], ['shelf', [0, 0.35, z + SHELF.depth / 2 + 0.75]]];
      for (const [face, at] of names) { const s = caption(face === 'shelf' ? 'Not placed yet' : panelName(face), c.ring); s.position.set(...at); s.name = face; fixed.add(s); }
      version++;
    });

    const resize = new ResizeObserver(() => {
      if (!root.clientWidth || !root.clientHeight) return;
      camera.aspect = root.clientWidth / root.clientHeight; camera.updateProjectionMatrix(); gl.setSize(root.clientWidth, root.clientHeight); version++;
    });
    resize.observe(root); setReady(true);

    const ray = new THREE.Raycaster();
    const socketAt = (x: number, y: number): string | undefined => {
      const rect = gl.domElement.getBoundingClientRect();
      ray.setFromCamera(new THREE.Vector2(((x - rect.left) / rect.width) * 2 - 1, -((y - rect.top) / rect.height) * 2 + 1), camera);
      return ray.intersectObjects(pickable)[0]?.object.userData.socket;
    };
    let press: [number, number] = [0, 0];
    const down = (e: PointerEvent) => { press = [e.clientX, e.clientY]; setHover(null); };
    const up = (e: PointerEvent) => { if (e.button === 0 && Math.hypot(e.clientX - press[0], e.clientY - press[1]) <= 4) props.onSelect(socketAt(e.clientX, e.clientY) ?? null); };
    const move = (e: PointerEvent) => {
      if (e.buttons) return;
      const id = socketAt(e.clientX, e.clientY), rect = root.getBoundingClientRect();
      gl.domElement.style.cursor = id ? 'pointer' : '';
      setHover(id ? { id, x: e.clientX - rect.left, y: e.clientY - rect.top } : null);
    };
    const leave = () => setHover(null);
    gl.domElement.addEventListener('pointerdown', down); gl.domElement.addEventListener('pointerup', up);
    gl.domElement.addEventListener('pointermove', move); gl.domElement.addEventListener('pointerleave', leave);

    let lastView = '', lastDrawn = 0;
    function tick(time = 0) {
      raf = requestAnimationFrame(tick);
      controls.update();
      // Nothing moved and nothing changed: the last frame still stands. It is drawn again now and then all
      // the same, because a browser may throw a still picture away while the tab is hidden.
      const now = `${version}|${camera.position.toArray().map(v => v.toFixed(3)).join(',')}`;
      if (now === lastView && time - lastDrawn < 500) return;
      lastView = now; lastDrawn = time;
      gl.render(scene, camera);
    }
    tick();
    onCleanup(() => {
      cancelAnimationFrame(raf); resize.disconnect(); controls.dispose();
      gl.domElement.removeEventListener('pointerdown', down); gl.domElement.removeEventListener('pointerup', up);
      gl.domElement.removeEventListener('pointermove', move); gl.domElement.removeEventListener('pointerleave', leave);
      gl.dispose(); gl.domElement.remove();
    });
  });

  // The sockets: redrawn when what is plugged in, where a socket is, what is picked or the scheme changes.
  createEffect(() => {
    if (!ready()) return;
    const c = look(), picked = props.selected;
    for (const o of [...sockets.children]) { sockets.remove(o); o.traverse(x => { const m = x as THREE.Mesh; m.geometry?.dispose(); (m.material as THREE.Material | undefined)?.dispose?.(); }); }
    pickable.length = 0;
    const byId = new Map(props.sockets.map(s => [s.id, s]));
    const shelfShown = props.sockets.some(s => s.face === 'shelf');
    untrack(() => scene.traverse(o => { if (o.name === 'shelf') o.visible = shelfShown; }));
    for (const slot of layoutSockets(props.sockets)) {
      const s = byId.get(slot.id)!;
      const { position, rotation } = spot(slot.face, slot.u, slot.v);
      const group = new THREE.Group(); group.position.set(...position); group.rotation.set(rotation[0], rotation[1], 0);
      const state = s.state === 'used' ? c.allow : s.state === 'slow' ? AMBER : null;
      const add = (w: number, h: number, depth: number, z: number, material: THREE.Material) => { const m = new THREE.Mesh(new THREE.BoxGeometry(w, h, depth), material); m.position.z = z; group.add(m); return m; };
      // The surround, the opening, and what marks the kind of socket.
      const surround = add(slot.w + 0.1, slot.h + 0.1, 0.05, 0.02, new THREE.MeshStandardMaterial({ color: new THREE.Color(c.device).lerp(new THREE.Color(c.background), s.state === 'off' ? 0.7 : 0.3), metalness: 0.6, roughness: 0.4 }));
      add(slot.w, slot.h, 0.05, 0.035, new THREE.MeshBasicMaterial({ color: '#05070a' }));
      if (s.shape === 'usb') add(slot.w * 0.82, slot.h * 0.3, 0.05, 0.05, new THREE.MeshBasicMaterial({ color: s.fast ? '#2f8fe8' : '#d9d9d4' })).position.y = -slot.h * 0.12;
      if (s.shape === 'rj45') add(slot.w * 0.3, slot.h * 0.2, 0.05, 0.05, new THREE.MeshBasicMaterial({ color: '#05070a' })).position.y = slot.h / 2;
      if (s.shape === 'sfp') add(slot.w * 0.9, slot.h * 0.12, 0.05, 0.05, new THREE.MeshBasicMaterial({ color: new THREE.Color(c.device).lerp(new THREE.Color(c.background), 0.45) })).position.y = -slot.h * 0.36;
      if (state) {
        // Something is plugged in: a plug stands out of the socket, in the colour of its state.
        const plug = add(slot.w * 0.86, slot.h * 0.78, 0.7, 0.36, new THREE.MeshStandardMaterial({ color: state, emissive: state, emissiveIntensity: 0.35, roughness: 0.5 }));
        plug.userData.socket = s.id; pickable.push(plug);
      }
      if (picked === s.id) {
        const ring = new THREE.LineSegments(new THREE.EdgesGeometry(new THREE.BoxGeometry(slot.w + 0.3, slot.h + 0.3, 0.08)), new THREE.LineBasicMaterial({ color: c.mark }));
        ring.position.z = 0.06; group.add(ring);
      }
      // A larger, unseen target: a socket is small on a screen.
      const target = add(slot.w + 0.24, slot.h + 0.24, 0.3, 0.12, new THREE.MeshBasicMaterial({ visible: false }));
      target.userData.socket = s.id; surround.userData.socket = s.id; pickable.push(target, surround);
      sockets.add(group);
    }
    sockets.updateMatrixWorld(true);
    version++;
  });

  return (
    <div ref={root} class="case-view">
      <div ref={host} class="case-webgl" />
      <Show when={failed()}><div class="webgl-fallback"><p class="muted-note">This browser cannot draw the 3D picture. Every socket is in the list below.</p></div></Show>
      <div class="case-turn" role="group" aria-label="Which side to look at">
        <button type="button" onClick={() => view('front')}>Front</button>
        <button type="button" onClick={() => view('back')}>Back</button>
      </div>
      <Show when={hovered()}>
        {s => <div class="map-tip" style={{ left: `${hover()!.x}px`, top: `${hover()!.y}px` }}><strong>{s().name}</strong><small>{s().standard}</small><small>{s().holds}</small></div>}
      </Show>
      <div class="map-legend">
        <span><i class="key-allow" />In use</span>
        <span><i class="key-slow" />Would be faster elsewhere</span>
        <span><i class="key-free" />Free</span>
        <span><i class="key-usb3" />USB 3</span>
        <span><i class="key-usb2" />USB 2.0</span>
        <span class="legend-hint">Drag to turn · scroll to zoom</span>
      </div>
    </div>
  );
}
