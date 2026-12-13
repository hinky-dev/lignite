import { onMount, onCleanup, createEffect } from 'solid-js';
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import type { ZoneInfo, Position } from './topology';

const palette = ['#e8a46c', '#8cb9a5', '#ac9dcc', '#7dabc2'];
export const sceneColor = (index: number) => palette[index % palette.length];

/** Upstream zones float behind the router; local zones fan out in front of it. */
export function scenePositions(zones: ZoneInfo[]): Record<string, Position> {
  const out: Record<string, Position> = {};
  const outside = zones.filter(z => z.kind === 'wan'), inside = zones.filter(z => z.kind !== 'wan');
  outside.forEach((z, i) => { out[z.name] = [(i - (outside.length - 1) / 2) * 3.4, 1.8, -3.5]; });
  const presets: Record<number, Position[]> = {
    1: [[0, 0, 3.8]],
    2: [[-4, 0, 1.8], [4, 0, 1.4]],
    3: [[-4, 0, 1.8], [0, 0, 3.8], [4, 0, 1.4]],
  };
  inside.forEach((z, i) => {
    const preset = presets[inside.length]?.[i];
    if (preset) { out[z.name] = preset; return; }
    const angle = (195 - (210 * i) / (inside.length - 1)) * Math.PI / 180;
    out[z.name] = [5.4 * Math.cos(angle), 0, 0.6 + 4.1 * Math.sin(angle)];
  });
  return out;
}

export default function NetworkScene(props: { zones: ZoneInfo[]; selected: string | null; onSelect: (z: string) => void; reset: number; focus?: [string, string]; blocked?: boolean }) {
  let host!: HTMLDivElement;
  let scene: THREE.Scene, camera: THREE.PerspectiveCamera, renderer: THREE.WebGLRenderer | undefined, controls: OrbitControls;
  let zoneGroup: THREE.Group;
  let nodes: THREE.Mesh[] = [], paths: THREE.Line[] = [], particles: THREE.Mesh[] = [];
  let hubLabel: THREE.Sprite | undefined;
  let frame = 0;
  let observer: ResizeObserver;

  const signature = () => props.zones.map(z => `${z.name}:${z.kind}`).join('|');

  function label(text: string, color: string) {
    const c = document.createElement('canvas');
    c.width = 512; c.height = 128;
    const ctx = c.getContext('2d')!;
    ctx.font = '600 37px sans-serif'; ctx.fillStyle = color; ctx.textAlign = 'center';
    ctx.fillText(text.length > 18 ? `${text.slice(0, 17)}…` : text, 256, 68);
    const m = new THREE.SpriteMaterial({ map: new THREE.CanvasTexture(c), transparent: true, depthTest: false });
    const s = new THREE.Sprite(m);
    s.scale.set(3.4, 0.85, 1);
    return s;
  }

  function dispose(root: THREE.Object3D) {
    root.traverse(o => {
      if (o instanceof THREE.Mesh || o instanceof THREE.Line) {
        o.geometry.dispose();
        (Array.isArray(o.material) ? o.material : [o.material]).forEach(m => m.dispose());
      }
      if (o instanceof THREE.Sprite) { o.material.map?.dispose(); o.material.dispose(); }
    });
  }

  function build(zones: ZoneInfo[]) {
    dispose(zoneGroup);
    zoneGroup.clear();
    nodes = []; paths = []; particles = [];
    const positions = scenePositions(zones);
    zones.forEach((zone, index) => {
      const p = positions[zone.name], color = sceneColor(index);
      const node = new THREE.Mesh(new THREE.BoxGeometry(1.35, 0.65, 1.35), new THREE.MeshStandardMaterial({ color, metalness: 0.25, roughness: 0.45 }));
      node.position.set(...p); node.userData.zone = zone.name; zoneGroup.add(node); nodes.push(node);
      const ring = new THREE.Mesh(new THREE.RingGeometry(1.1, 1.13, 64), new THREE.MeshBasicMaterial({ color, side: THREE.DoubleSide, transparent: true, opacity: 0.4 }));
      ring.rotation.x = -Math.PI / 2; ring.position.set(p[0], p[1] - 0.36, p[2]); zoneGroup.add(ring);
      const l = label(zone.name, color); l.position.set(p[0], p[1] + 1.1, p[2]); zoneGroup.add(l);
      const curve = new THREE.QuadraticBezierCurve3(new THREE.Vector3(0, 0.2, -0.2), new THREE.Vector3(p[0] / 2, 1.5, p[2] / 2), new THREE.Vector3(...p));
      const line = new THREE.Line(new THREE.BufferGeometry().setFromPoints(curve.getPoints(64)), new THREE.LineBasicMaterial({ color, transparent: true, opacity: 0.7 }));
      line.userData.zone = zone.name; line.userData.curve = curve; line.userData.color = color; zoneGroup.add(line); paths.push(line);
      const dot = new THREE.Mesh(new THREE.SphereGeometry(0.065, 8, 8), new THREE.MeshBasicMaterial({ color: '#e6f6ec' }));
      zoneGroup.add(dot); particles.push(dot);
    });
  }

  onMount(() => {
    scene = new THREE.Scene(); scene.background = new THREE.Color('#151c1b'); scene.fog = new THREE.Fog('#151c1b', 18, 40);
    camera = new THREE.PerspectiveCamera(42, 1, 0.1, 100); camera.position.set(11, 12, 15);
    try { renderer = new THREE.WebGLRenderer({ antialias: true }); } catch {
      host.innerHTML = '<div class="webgl-fallback">3D rendering is unavailable in this browser. Use the zone buttons and the tables to explore your network.</div>';
      return;
    }
    const gl = renderer;
    gl.setPixelRatio(Math.min(devicePixelRatio, 2)); host.appendChild(gl.domElement);
    gl.domElement.setAttribute('aria-label', 'Interactive 3D network. Drag to orbit, scroll to zoom. Zone selection is also available using the buttons below.');
    controls = new OrbitControls(camera, gl.domElement); controls.enableDamping = true; controls.minDistance = 9; controls.maxDistance = 27; controls.maxPolarAngle = Math.PI / 2.15; controls.target.set(0, 0, 0);
    scene.add(new THREE.AmbientLight('#c4e4d9', 2));
    const light = new THREE.DirectionalLight('#ffffff', 3); light.position.set(4, 10, 6); scene.add(light);
    const grid = new THREE.GridHelper(36, 36, '#34453f', '#25302d'); grid.position.y = -0.65; scene.add(grid);
    const hub = new THREE.Mesh(new THREE.CylinderGeometry(1.15, 1.15, 0.5, 6), new THREE.MeshStandardMaterial({ color: '#d9e8df', metalness: 0.4, roughness: 0.45 }));
    hub.position.set(0, 0, -0.2); scene.add(hub);
    hubLabel = label('LIGNITE', '#e5eee8'); hubLabel.position.set(0, 1.15, -0.2); scene.add(hubLabel);
    zoneGroup = new THREE.Group(); scene.add(zoneGroup);
    build(props.zones);
    zoneGroup.userData.signature = signature();
    let down = [0, 0];
    gl.domElement.addEventListener('pointerdown', e => { down = [e.clientX, e.clientY]; });
    gl.domElement.addEventListener('pointerup', e => {
      if (Math.hypot(e.clientX - down[0], e.clientY - down[1]) > 5) return;
      const r = gl.domElement.getBoundingClientRect();
      const ray = new THREE.Raycaster();
      ray.setFromCamera(new THREE.Vector2(((e.clientX - r.left) / r.width) * 2 - 1, -((e.clientY - r.top) / r.height) * 2 + 1), camera);
      const hit = ray.intersectObjects(nodes)[0];
      if (hit) props.onSelect(hit.object.userData.zone);
    });
    observer = new ResizeObserver(() => { const w = host.clientWidth, h = host.clientHeight; if (!w || !h) return; camera.aspect = w / h; camera.updateProjectionMatrix(); gl.setSize(w, h); });
    observer.observe(host);
    const animate = (t: number) => {
      frame = requestAnimationFrame(animate);
      nodes.forEach(n => { const active = props.selected === n.userData.zone; n.scale.setScalar(active ? 1.16 : 1); (n.material as THREE.MeshStandardMaterial).emissive.set(active ? '#253e33' : '#000000'); });
      paths.forEach((path, i) => {
        const active = !props.focus || props.focus.includes(path.userData.zone);
        const mat = path.material as THREE.LineBasicMaterial;
        mat.opacity = active ? 0.85 : 0.13;
        mat.color.set(props.focus && active && props.blocked ? '#e18477' : path.userData.color);
        particles[i].visible = active;
        particles[i].position.copy(path.userData.curve.getPoint((t / 4500 + i * 0.23) % 1));
      });
      controls.update(); gl.render(scene, camera);
    };
    frame = requestAnimationFrame(animate);
  });

  // Rebuild the zone markers whenever the set of zones changes.
  createEffect(() => {
    const current = signature();
    if (!renderer || !zoneGroup || current === zoneGroup.userData.signature) return;
    build(props.zones);
    zoneGroup.userData.signature = current;
  });
  createEffect(() => { props.reset; if (camera && controls) { camera.position.set(11, 12, 15); controls.target.set(0, 0, 0); controls.update(); } });
  onCleanup(() => {
    cancelAnimationFrame(frame); observer?.disconnect(); controls?.dispose();
    if (scene) dispose(scene);
    renderer?.dispose();
  });
  return <div ref={host} class="three-scene" />;
}
