import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';

const UP = new THREE.Vector3(0, 1, 0);
const HOTKEYS = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', '-', '='];

const el = {
  canvas: document.getElementById('glCanvas'),
  grid: document.getElementById('grid'),
  status: document.getElementById('statusText'),
  playBtn: document.getElementById('playBtn'),
  nextFightBtn: document.getElementById('nextFightBtn'),
  speedSelect: document.getElementById('speedSelect'),
  timeSlider: document.getElementById('timeSlider'),
  timeLabel: document.getElementById('timeLabel'),
  proxInput: document.getElementById('proxInput'),
  proxVal: document.getElementById('proxVal'),
  dmgInput: document.getElementById('dmgInput'),
  dmgVal: document.getElementById('dmgVal'),
  layoutSelect: document.getElementById('layoutSelect'),
  onAirLabel: document.getElementById('onAirLabel'),
  commandPreview: document.getElementById('commandPreview'),
  perfLabel: document.getElementById('perfLabel'),
};

const state = {
  match: null,
  heroes: {},
  playing: true,
  speed: 1.0,
  currentTime: 0,
  minTime: 0,
  maxTime: 0,
  onAirSlot: 1,
  proxThreshold: 750,
  dmgThreshold: 120,
  cards: new Map(), // slot -> { cell, hpText, hpFill, soulsText, fightPill, airPill, deadPill, camera, heroGroup, fallbackGroup, heroModel }
  fightTimes: [],
  fpsFrames: 0,
  fpsLastAt: performance.now(),
};

function s2ToThree(x, y, z, out = new THREE.Vector3()) {
  return out.set(x, z, -y);
}

function normalizePitch(deg) {
  let a = deg % 360;
  if (a > 180) a -= 360;
  if (a < -180) a += 360;
  return THREE.MathUtils.clamp(a, -85, 85);
}

function s2AnglesToForward(pitchDeg, yawDeg, out = new THREE.Vector3()) {
  const p = THREE.MathUtils.degToRad(normalizePitch(pitchDeg));
  const y = THREE.MathUtils.degToRad(yawDeg);
  const cp = Math.cos(p);
  return out.set(cp * Math.cos(y), -Math.sin(p), -cp * Math.sin(y)).normalize();
}

function lerpAngleDeg(a, b, t) {
  let diff = ((b - a + 540) % 360) - 180;
  return a + diff * t;
}

function formatTime(sec) {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}`;
}

function createHeroRig(team, heroName) {
  const group = new THREE.Group();
  const isAmber = team === 2;
  const primary = isAmber ? 0xf59e0b : 0x38bdf8;
  const trim = isAmber ? 0xfef08a : 0xbae6fd;

  const bodyMat = new THREE.MeshLambertMaterial({ color: primary });
  const headMat = new THREE.MeshLambertMaterial({ color: trim });
  const visorMat = new THREE.MeshBasicMaterial({ color: 0xffffff });
  const ringMat = new THREE.MeshBasicMaterial({
    color: primary,
    side: THREE.DoubleSide,
    transparent: true,
    opacity: 0.55,
  });

  const fallbackGroup = new THREE.Group();
  // Capsule-like torso (~72u total height matching Deadlock hero scale)
  const torso = new THREE.Mesh(new THREE.CylinderGeometry(16, 13, 46, 10), bodyMat);
  torso.position.y = 32;
  fallbackGroup.add(torso);

  const head = new THREE.Mesh(new THREE.SphereGeometry(11, 10, 8), headMat);
  head.position.y = 63;
  fallbackGroup.add(head);

  // Forward look visor / barrel facing +X in local rig space before yaw rotation
  const visor = new THREE.Mesh(new THREE.BoxGeometry(18, 5, 7), visorMat);
  visor.position.set(12, 62, 0);
  fallbackGroup.add(visor);
  group.add(fallbackGroup);

  // Ground team ring
  const ring = new THREE.Mesh(new THREE.RingGeometry(24, 32, 24), ringMat);
  ring.rotation.x = -Math.PI / 2;
  ring.position.y = 2;
  group.add(ring);

  // Thin aim laser beam for readability across viewports
  const beamGeo = new THREE.BufferGeometry().setFromPoints([
    new THREE.Vector3(16, 62, 0),
    new THREE.Vector3(260, 62, 0),
  ]);
  const beamMat = new THREE.LineBasicMaterial({
    color: trim,
    transparent: true,
    opacity: 0.45,
  });
  const beam = new THREE.Line(beamGeo, beamMat);
  group.add(beam);

  // Alert beacon halo above hero when in combat (toggled dynamically)
  const alertGeo = new THREE.RingGeometry(34, 44, 24);
  const alertMat = new THREE.MeshBasicMaterial({
    color: 0xef4444,
    side: THREE.DoubleSide,
    transparent: true,
    opacity: 0.9,
  });
  const alertRing = new THREE.Mesh(alertGeo, alertMat);
  alertRing.rotation.x = -Math.PI / 2;
  alertRing.position.y = 4;
  alertRing.visible = false;
  group.add(alertRing);

  group.userData = { fallbackGroup, alertRing, team, heroName };
  return group;
}

function buildGridCards(playersMeta, scene) {
  el.grid.innerHTML = '';
  const sorted = [...playersMeta].sort((a, b) => a.slot - b.slot);

  for (let i = 0; i < sorted.length; i++) {
    const meta = sorted[i];
    const heroName = state.heroes[String(meta.hero_id)] || `Hero #${meta.hero_id}`;
    const isAmber = meta.team === 2;
    const hotkey = HOTKEYS[meta.slot - 1] ?? String(meta.slot);

    const cell = document.createElement('div');
    cell.className = `cell ${isAmber ? 'team-amber' : 'team-sapphire'}`;
    cell.dataset.slot = String(meta.slot);
    cell.innerHTML = `
      <div class="cell-top">
        <div class="cell-title">
          <span class="slot-key">${hotkey}</span>
          <span>${heroName}</span>
          <span style="color:#94a3b8;font-weight:400;">${escapeHtml(meta.name)}</span>
        </div>
        <div class="badges">
          <span class="pill fight" style="display:none">FIGHT</span>
          <span class="pill dead" style="display:none">DEAD</span>
          <span class="pill air" style="display:none">ON AIR</span>
        </div>
      </div>
      <div class="cell-bottom">
        <div class="hp-row">
          <span class="hp-text mono">HP --/--</span>
          <span class="souls-text mono">Lv 1</span>
        </div>
        <div class="hp-bar"><div class="hp-fill" style="width:100%"></div></div>
      </div>
    `;
    cell.addEventListener('click', () => setOnAir(meta.slot));
    el.grid.appendChild(cell);

    const camera = new THREE.PerspectiveCamera(68, 16 / 9, 15, 22000);
    const heroGroup = createHeroRig(meta.team, heroName);
    scene.add(heroGroup);

    state.cards.set(meta.slot, {
      meta,
      heroName,
      cell,
      hpText: cell.querySelector('.hp-text'),
      soulsText: cell.querySelector('.souls-text'),
      hpFill: cell.querySelector('.hp-fill'),
      fightPill: cell.querySelector('.pill.fight'),
      deadPill: cell.querySelector('.pill.dead'),
      airPill: cell.querySelector('.pill.air'),
      camera,
      heroGroup,
    });
  }

  setOnAir(sorted[0]?.slot ?? 1);
}

function escapeHtml(s) {
  return s.replace(/[&<>"']/g, (c) => ({
    '&': '&amp;',
    '<': '&lt;',
    '>': '&gt;',
    '"': '&quot;',
    "'": '&#39;',
  }[c]));
}

function setOnAir(slot) {
  if (!state.cards.has(slot)) return;
  state.onAirSlot = slot;
  for (const [s, card] of state.cards.entries()) {
    const active = s === slot;
    card.cell.classList.toggle('on-air', active);
    card.airPill.style.display = active ? 'inline-block' : 'none';
  }
  const activeCard = state.cards.get(slot);
  el.onAirLabel.textContent = `Slot ${slot} — ${activeCard.heroName} (${activeCard.meta.name}) [Hotkey: SpectatorPlayer${slot}]`;
  el.commandPreview.textContent = `citadel_spectate_topbar_player ${slot}`;
}

function findFrameBracket(frames, t) {
  if (!frames.length) return [null, null, 0];
  if (t <= frames[0].t) return [frames[0], frames[0], 0];
  const last = frames[frames.length - 1];
  if (t >= last.t) return [last, last, 0];

  let lo = 0;
  let hi = frames.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (frames[mid].t <= t) lo = mid;
    else hi = mid;
  }
  const f0 = frames[lo];
  const f1 = frames[hi];
  const span = Math.max(1e-4, f1.t - f0.t);
  return [f0, f1, THREE.MathUtils.clamp((t - f0.t) / span, 0, 1)];
}

function computeFightTimes(frames) {
  const hits = [];
  let lastAdded = -999;
  for (const f of frames) {
    const hot = f.players.some((p) => p.alive && p.recent_dmg >= 150);
    if (hot && f.t - lastAdded >= 6.0) {
      hits.push(f.t);
      lastAdded = f.t;
    }
  }
  return hits;
}

function wireControls() {
  el.playBtn.addEventListener('click', () => {
    state.playing = !state.playing;
    el.playBtn.textContent = state.playing ? 'Pause' : 'Play';
  });

  el.speedSelect.addEventListener('change', () => {
    state.speed = parseFloat(el.speedSelect.value) || 1;
  });

  el.timeSlider.addEventListener('input', () => {
    state.currentTime = parseFloat(el.timeSlider.value);
  });

  el.proxInput.addEventListener('input', () => {
    state.proxThreshold = parseInt(el.proxInput.value, 10);
    el.proxVal.textContent = String(state.proxThreshold);
  });

  el.dmgInput.addEventListener('input', () => {
    state.dmgThreshold = parseInt(el.dmgInput.value, 10);
    el.dmgVal.textContent = String(state.dmgThreshold);
  });

  el.layoutSelect.addEventListener('change', () => {
    el.grid.className = `grid ${el.layoutSelect.value === 'grid6x2' ? 'layout-grid6x2' : 'layout-teams'}`;
  });

  el.nextFightBtn.addEventListener('click', () => {
    const next = state.fightTimes.find((t) => t > state.currentTime + 0.5) ?? state.fightTimes[0];
    if (next !== undefined) {
      state.currentTime = Math.max(state.minTime, next - 1.0);
    }
  });

  window.addEventListener('keydown', (e) => {
    if (e.code === 'Space') {
      e.preventDefault();
      el.playBtn.click();
      return;
    }
    const idx = HOTKEYS.indexOf(e.key);
    if (idx !== -1) {
      setOnAir(idx + 1);
    }
  });
}

async function init() {
  wireControls();

  const renderer = new THREE.WebGLRenderer({
    canvas: el.canvas,
    antialias: false,
    powerPreference: 'high-performance',
  });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 1.5));
  renderer.setScissorTest(true);
  renderer.autoClear = false;

  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0x1e293b);
  scene.fog = new THREE.FogExp2(0x1e293b, 0.000075);

  const hemi = new THREE.HemisphereLight(0xf1f5f9, 0x475569, 1.55);
  scene.add(hemi);
  const sun = new THREE.DirectionalLight(0xfffbeb, 1.35);
  sun.position.set(6000, 14000, 5000);
  scene.add(sun);
  const fill = new THREE.DirectionalLight(0x93c5fd, 0.7);
  fill.position.set(-7000, 6000, -6000);
  scene.add(fill);

  // Subtle base ground plane well below street level
  const floor = new THREE.Mesh(
    new THREE.PlaneGeometry(45000, 45000),
    new THREE.MeshLambertMaterial({ color: 0x162030 })
  );
  floor.rotation.x = -Math.PI / 2;
  floor.position.y = -400;
  scene.add(floor);

  el.status.textContent = 'Loading map mesh, heroes & replay frames...';

  const [heroesRes, matchRes] = await Promise.all([
    fetch('./data/heroes.json').then((r) => r.json()),
    fetch('./data/match_frames.json').then((r) => r.json()),
  ]);

  state.heroes = heroesRes;
  state.match = matchRes;

  const frames = matchRes.frames;
  state.minTime = frames[0]?.t ?? 0;
  state.maxTime = frames[frames.length - 1]?.t ?? 0;
  // Start playback around active laning (~140s) instead of pre-game wait
  state.currentTime = Math.min(state.maxTime, Math.max(state.minTime, 140));
  el.timeSlider.min = String(state.minTime);
  el.timeSlider.max = String(state.maxTime);
  el.timeSlider.value = String(state.currentTime);

  state.fightTimes = computeFightTimes(frames);
  buildGridCards(matchRes.players, scene);

  el.status.textContent = `Loaded ${frames.length} frames (${state.fightTimes.length} fight moments). Loading 3D map...`;

  // Load simplified dl_midtown glb + real low-poly hero GLBs
  const loader = new GLTFLoader();
  Promise.all(
    [...state.cards.values()].map(async (card) => {
      try {
        const heroGltf = await loader.loadAsync(`./data/heroes/${card.meta.hero_id}.glb`);
        const root = heroGltf.scene;
        const box = new THREE.Box3().setFromObject(root);
        const size = box.getSize(new THREE.Vector3());
        if (size.y > 0.05 && size.y < 12) {
          root.scale.setScalar(76 / size.y);
          box.setFromObject(root);
        }
        // Align feet cleanly to y=0 and rotate +Z forward -> +X local rig forward
        root.position.y -= box.min.y;
        root.rotation.y = Math.PI / 2;
        root.traverse((obj) => {
          if (obj.isMesh) {
            obj.material = new THREE.MeshLambertMaterial({
              vertexColors: true,
              flatShading: true,
            });
          }
        });
        card.heroGroup.add(root);
        card.heroGroup.userData.fallbackGroup.visible = false;
      } catch {
        // Keep stylized fallback silhouette if hero GLB unavailable
      }
    })
  );

  try {
    const gltf = await loader.loadAsync('./data/dl_midtown_simple.glb');
    const mapRoot = gltf.scene;
    // Rotate Source 2 Z-up (x, y, z) -> Three.js Y-up (x, z, -y)
    mapRoot.rotation.x = -Math.PI / 2;
    mapRoot.traverse((obj) => {
      if (obj.isMesh) {
        obj.material = new THREE.MeshLambertMaterial({
          vertexColors: true,
          flatShading: true,
          side: THREE.FrontSide,
        });
      }
    });
    scene.add(mapRoot);
    el.status.textContent = `Ready • ${frames.length} frames • ${state.fightTimes.length} fights • 12 POV active`;
  } catch (err) {
    console.warn('Map GLB not loaded yet, running with reference grid:', err);
    const gridHelper = new THREE.GridHelper(32000, 64, 0x334155, 0x1e293b);
    scene.add(gridHelper);
    el.status.textContent = `Map mesh missing/loading — grid fallback active (${frames.length} frames)`;
  }

  const tmpPos = new THREE.Vector3();
  const tmpPos2 = new THREE.Vector3();
  const tmpFwd = new THREE.Vector3();
  const tmpRight = new THREE.Vector3();
  const tmpEye = new THREE.Vector3();
  const tmpCam = new THREE.Vector3();
  const tmpLook = new THREE.Vector3();
  const interpolatedPositions = new Map();

  let lastFrameMs = performance.now();

  function animate(now) {
    requestAnimationFrame(animate);

    const dt = Math.min(0.1, (now - lastFrameMs) / 1000);
    lastFrameMs = now;

    if (state.playing) {
      state.currentTime += dt * state.speed;
      if (state.currentTime > state.maxTime) state.currentTime = state.minTime;
      el.timeSlider.value = String(state.currentTime);
    }
    el.timeLabel.textContent = `${formatTime(state.currentTime)} / ${formatTime(state.maxTime)}`;

    const width = window.innerWidth;
    const height = window.innerHeight;
    if (el.canvas.width !== Math.floor(width * renderer.getPixelRatio()) ||
        el.canvas.height !== Math.floor(height * renderer.getPixelRatio())) {
      renderer.setSize(width, height, false);
    }

    const [f0, f1, alpha] = findFrameBracket(frames, state.currentTime);
    const map1 = new Map();
    if (f1) {
      for (const p of f1.players) map1.set(p.slot, p);
    }

    // 1. Update all 12 hero transforms and cache positions for proximity check
    interpolatedPositions.clear();
    const frameStates = new Map();
    if (f0) {
      for (const p0 of f0.players) {
        const p1 = map1.get(p0.slot) ?? p0;
        const pos = s2ToThree(
          THREE.MathUtils.lerp(p0.x, p1.x, alpha),
          THREE.MathUtils.lerp(p0.y, p1.y, alpha),
          THREE.MathUtils.lerp(p0.z, p1.z, alpha),
          tmpPos2.clone()
        );
        const yaw = lerpAngleDeg(p0.yaw, p1.yaw, alpha);
        const pitch = lerpAngleDeg(p0.pitch, p1.pitch, alpha);
        const hp = Math.round(THREE.MathUtils.lerp(p0.hp, p1.hp, alpha));
        const maxHp = Math.max(1, p0.max_hp);
        const dmg = Math.max(p0.recent_dmg, p1.recent_dmg);

        interpolatedPositions.set(p0.slot, { pos, team: p0.team, alive: p0.alive });
        frameStates.set(p0.slot, {
          pos,
          yaw,
          pitch,
          hp,
          maxHp,
          alive: p0.alive,
          level: p0.level,
          souls: p0.souls,
          dmg,
        });
      }
    }

    // 2. Update card HUDs, hero meshes, proximity/damage alerts, and cameras
    for (const [slot, card] of state.cards.entries()) {
      const st = frameStates.get(slot);
      if (!st) continue;

      card.heroGroup.visible = st.alive;
      card.heroGroup.position.copy(st.pos);

      s2AnglesToForward(st.pitch, st.yaw, tmpFwd);
      // Local rig faces +X; rotate around Y so +X matches horizontal heading of tmpFwd
      const horizYaw = Math.atan2(-tmpFwd.z, tmpFwd.x);
      card.heroGroup.rotation.y = horizYaw;

      let nearEnemy = false;
      if (st.alive) {
        const threshSq = state.proxThreshold * state.proxThreshold;
        for (const [otherSlot, other] of interpolatedPositions.entries()) {
          if (otherSlot === slot || !other.alive || other.team === card.meta.team) continue;
          if (st.pos.distanceToSquared(other.pos) <= threshSq) {
            nearEnemy = true;
            break;
          }
        }
      }

      const inDanger = st.alive && (st.dmg >= state.dmgThreshold || nearEnemy);
      card.heroGroup.userData.alertRing.visible = inDanger;

      card.cell.classList.toggle('alert', inDanger);
      card.cell.classList.toggle('dead', !st.alive);
      card.fightPill.style.display = inDanger ? 'inline-block' : 'none';
      card.deadPill.style.display = st.alive ? 'none' : 'inline-block';

      const hpPct = THREE.MathUtils.clamp((st.hp / st.maxHp) * 100, 0, 100);
      card.hpFill.style.width = `${hpPct.toFixed(1)}%`;
      card.hpText.textContent = st.alive ? `${st.hp}/${st.maxHp}` : 'DEAD';
      card.soulsText.textContent = `Lv ${st.level} · ${(st.souls / 1000).toFixed(1)}k`;

      // Position over-the-shoulder spectator camera (slightly tighter & higher to avoid close wall overlap)
      tmpEye.copy(st.pos).addScaledVector(UP, 74);
      tmpRight.crossVectors(tmpFwd, UP).normalize();
      tmpCam
        .copy(tmpEye)
        .addScaledVector(tmpFwd, -135)
        .addScaledVector(UP, 56)
        .addScaledVector(tmpRight, 24);
      tmpLook.copy(tmpEye).addScaledVector(tmpFwd, 450);

      card.camera.position.copy(tmpCam);
      card.camera.lookAt(tmpLook);
    }

    // 3. Render all 12 viewports in ONE WebGL pass using scissor + viewport
    renderer.setScissorTest(false);
    renderer.clear(true, true, false);
    renderer.setScissorTest(true);

    for (const card of state.cards.values()) {
      const rect = card.cell.getBoundingClientRect();
      if (rect.width <= 1 || rect.height <= 1) continue;

      const left = Math.floor(rect.left);
      const bottom = Math.floor(height - rect.bottom);
      const w = Math.floor(rect.width);
      const h = Math.floor(rect.height);

      card.camera.aspect = w / h;
      card.camera.updateProjectionMatrix();

      renderer.setViewport(left, bottom, w, h);
      renderer.setScissor(left, bottom, w, h);
      renderer.render(scene, card.camera);
    }

    state.fpsFrames += 1;
    if (now - state.fpsLastAt >= 500) {
      const fps = Math.round((state.fpsFrames * 1000) / (now - state.fpsLastAt));
      const calls = renderer.info.render.calls;
      el.perfLabel.textContent = `FPS: ${fps} · DrawCalls: ${calls}`;
      state.fpsFrames = 0;
      state.fpsLastAt = now;
    }
  }

  requestAnimationFrame(animate);
}

init();
