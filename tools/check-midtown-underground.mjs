import { openSync, readSync, closeSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const [mapPath, collisionPath] = process.argv.slice(2);
if (!mapPath || !collisionPath) {
  throw new Error('Usage: node tools/check-midtown-underground.mjs <prepared-map.gltf> <camera-collision.bin>');
}

// Coordinates in Source inches. Tunnel XY comes from the two central soundscapes.
// Tunnel and hotel reference surfaces come from the detailed scene and world physics.
const probes = [
  { name: 'Mid Boss arena', surface: [0, 0, -832] },
  { name: 'Central small tunnel east', surface: [1068.57, -385.77, -640] },
  { name: 'Central small tunnel west', surface: [-1104.69, 382.59, -640] },
  { name: 'Doorman hotel start', surface: [-792.375, 4549, -1728] },
  { name: 'Doorman hotel lower hall', surface: [-1100, 4549, -1728] },
  { name: 'Doorman hotel lower exit', surface: [-2693.09, 4541.57, -1517] },
];

function world([x, y, z]) {
  return [x * 0.01, z * 0.01, -y * 0.01];
}

function heightAt([x, , z], a, b, c) {
  const ux = b[0] - a[0], uz = b[2] - a[2];
  const vx = c[0] - a[0], vz = c[2] - a[2];
  const det = ux * vz - vx * uz;
  if (Math.abs(det) < 1e-10) return;
  const dx = x - a[0], dz = z - a[2];
  const u = (dx * vz - vx * dz) / det;
  const v = (ux * dz - dx * uz) / det;
  if (u >= -1e-7 && v >= -1e-7 && u + v <= 1.0000001) {
    return a[1] + u * (b[1] - a[1]) + v * (c[1] - a[1]);
  }
}

for (const probe of probes) {
  probe.position = world(probe.surface);
  probe.mapError = Infinity;
  probe.collisionError = Infinity;
}

function measure(a, b, c, candidates, key) {
  for (const probe of candidates) {
    const height = heightAt(probe.position, a, b, c);
    if (height !== undefined) {
      probe[key] = Math.min(probe[key], Math.abs(height - probe.position[1]));
    }
  }
}

const map = JSON.parse(readFileSync(mapPath, 'utf8'));
const files = map.buffers.map((buffer) => openSync(join(dirname(mapPath), buffer.uri), 'r'));
function accessor(id) {
  const entry = map.accessors[id];
  const view = map.bufferViews[entry.bufferView];
  const start = (view.byteOffset ?? 0) + (entry.byteOffset ?? 0);
  const componentSize = { 5121: 1, 5123: 2, 5125: 4, 5126: 4 }[entry.componentType];
  const stride = view.byteStride ?? componentSize * (entry.type === 'VEC3' ? 3 : 1);
  const data = Buffer.alloc(view.byteLength - (entry.byteOffset ?? 0));
  if (readSync(files[view.buffer], data, 0, data.length, start) !== data.length) {
    throw new Error(`Truncated accessor ${id}`);
  }
  return { data, stride, count: entry.count };
}
try {
  for (const id of map.scenes[map.scene ?? 0].nodes) {
    const node = map.nodes[id];
    if (node.mesh == null) continue;
    if (node.matrix || node.translation || node.rotation || node.scale || node.children) {
      throw new Error('Expected world-space flat nodes from the Midtown preparation tools');
    }
    for (const primitive of map.meshes[node.mesh].primitives) {
      const { min, max } = map.accessors[primitive.attributes.POSITION];
      const candidates = probes.filter(({ position: [x, y, z] }) =>
        x >= min[0] && x <= max[0] && y >= min[1] - 3 && y <= max[1] + 3 && z >= min[2] && z <= max[2]);
      if (!candidates.length) continue;
      const positions = accessor(primitive.attributes.POSITION);
      const indices = accessor(primitive.indices);
      function vertex(index) {
        const offset = indices.data.readUIntLE(index * indices.stride, indices.stride) * positions.stride;
        return [0, 4, 8].map((component) => positions.data.readFloatLE(offset + component));
      }
      for (let i = 0; i < indices.count; i += 3) {
        measure(vertex(i), vertex(i + 1), vertex(i + 2), candidates, 'mapError');
      }
    }
  }
} finally {
  for (const file of files) closeSync(file);
}

const collision = readFileSync(collisionPath);
if (collision.toString('ascii', 0, 4) !== 'DLC1' || collision.length !== 8 + collision.readUInt32LE(4) * 18) {
  throw new Error('Expected a complete camera collision file');
}
function collisionVertex(offset) {
  return world([0, 2, 4].map((component) => collision.readInt16LE(offset + component)));
}
for (let offset = 8; offset < collision.length; offset += 18) {
  measure(collisionVertex(offset), collisionVertex(offset + 6), collisionVertex(offset + 12), probes, 'collisionError');
}
for (const probe of probes) {
  const renderPass = probe.mapError <= 0.15;
  const collisionPass = probe.collisionError <= 0.15;
  console.log(`${probe.name}: render ${probe.mapError.toFixed(3)}, collision ${probe.collisionError.toFixed(3)} scene units from the reference surface`);
  if (!(renderPass && collisionPass)) process.exitCode = 1;
}
