import { execFileSync } from 'node:child_process';
import { copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { basename, extname, join } from 'node:path';
import { encodeGlb } from './compact-grid-model.mjs';
import { resourceId } from './particle-reference/catalog-inspection.mjs';
import { visualCandidates } from './projectile-visuals.mjs';

const [viewer, extractor, report, destination, work, ...archives] = process.argv.slice(2);
if (!work || archives.length === 0) {
  throw new Error('Usage: export-projectile-models <viewer> <map-extractor> <audit.json> <output> <new-work-dir> <archive.vpk> [...]');
}

const observations = JSON.parse(await readFile(report, 'utf8'));
const absentModel = resourceId('models/null.vmdl');
const modelIds = new Set(observations.map(({ model }) => model)
  .filter((id) => /^[\da-f]{16}$/.test(id) && ![absentModel, '0000000000000000', 'ffffffffffffffff'].includes(id)));
const particleIds = new Set(observations.flatMap(({ observation }) => Object.keys(observation.particle_defs ?? {})));
if (!modelIds.size && !particleIds.size) throw new Error('No recorded projectile visual IDs.');

await mkdir(work);
await mkdir(destination, { recursive: true });
const sources = new Map();
for (const archive of archives) {
  const raw = execFileSync(viewer, ['-i', archive, '-l', '-e', 'vmdl_c,vtex_c'], {
    encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
  });
  for (const line of raw.split(/\r?\n/)) {
    const path = line.match(/^(.+\.(?:vmdl|vtex)_c)\s+CRC:/)?.[1];
    if (!path) continue;
    const canonical = path.slice(0, -2).toLowerCase();
    const id = resourceId(canonical);
    if (!sources.has(id)) sources.set(id, { archive, path });
  }
}

async function selfContainedGlb(file, directory) {
  const buffer = await readFile(file);
  if (buffer.toString('ascii', 0, 4) !== 'glTF') throw new Error('Invalid GLB header');
  const length = buffer.readUInt32LE(12);
  const json = JSON.parse(buffer.toString('utf8', 20, 20 + length));
  if (!json.meshes?.some((mesh) => mesh.primitives?.length)) throw new Error('No model geometry');
  if (json.skins?.some((skin) => skin.joints.length > 256)) throw new Error('Too many GLB joints');
  const chunks = [buffer.subarray(28 + length)];
  let offset = chunks[0].length;
  for (const image of json.images ?? []) {
    if (!image.uri || image.uri.startsWith('data:')) continue;
    const texture = decodeURIComponent(image.uri);
    if (/[\\/:]/.test(texture) || basename(texture) !== texture) throw new Error('Unexpected image path');
    const mime = { '.png': 'image/png', '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg' }[extname(texture).toLowerCase()];
    if (!mime) throw new Error(`Unsupported image type for ${texture}`);
    const bytes = await readFile(join(directory, texture));
    const padding = (4 - offset % 4) % 4;
    if (padding) chunks.push(Buffer.alloc(padding));
    offset += padding;
    image.bufferView = json.bufferViews.push({ buffer: 0, byteOffset: offset, byteLength: bytes.length }) - 1;
    image.mimeType = mime;
    delete image.uri;
    chunks.push(bytes);
    offset += bytes.length;
  }
  return encodeGlb(json, Buffer.concat(chunks));
}

const exported = new Map();
async function exportAsset(id, extension) {
  if (exported.has(id)) return exported.get(id);
  const source = sources.get(id);
  if (!source) return 'outside supplied archives';
  const directory = join(work, id);
  const result = await (async () => {
    try {
      await mkdir(directory);
      if (extension === 'glb') {
        const output = join(directory, 'model.glb');
        execFileSync(viewer, ['-i', source.archive, '-f', source.path, '-o', output,
          '--gltf_export_format', 'glb', '--gltf_textures_adapt', '-q']);
        await writeFile(join(destination, `${id}.glb`), await selfContainedGlb(output, directory));
      } else {
        execFileSync(viewer, ['-i', source.archive, '-f', source.path, '-o', directory, '-d', '-q']);
        const png = source.path.replace(/\.vtex_c$/, '.png');
        await copyFile(join(directory, png), join(destination, `${id}.png`));
      }
    } catch (error) {
      return error.stderr?.toString().trim() || error.message;
    }
    return null;
  })();
  exported.set(id, result);
  return result;
}

const unavailable = [];
for (const id of modelIds) {
  const error = await exportAsset(id, 'glb');
  if (error) unavailable.push({ id, reason: error });
}

const particles = {};
if (particleIds.size) {
  const input = join(work, 'particles.json');
  const imported = join(work, 'imported');
  const resources = Object.fromEntries([...particleIds].map((id) => [id, {}]));
  await writeFile(input, JSON.stringify({ resources }));
  execFileSync(extractor, ['import-particle-effects', archives[0], input, imported,
    '--extract-all', ...archives.slice(1).flatMap((archive) => ['--archive', archive])]);
  const manifest = JSON.parse(await readFile(join(imported, 'manifest.json'), 'utf8'));
  const roots = new Map(Object.entries(manifest.observed).map(([root, observation]) => [observation.id, root]));
  for (const id of [...particleIds].sort()) {
    const root = roots.get(id);
    const errors = [];
    if (root) {
      for await (const visual of visualCandidates(join(imported, 'compiled'), root)) {
        const model = visual.kind === 'model';
        const asset = resourceId(model ? visual.source : visual.texture);
        const error = await exportAsset(asset, model ? 'glb' : 'png');
        if (error) {
          errors.push({ asset, error });
          continue;
        }
        particles[id] = model
          ? { kind: 'model', asset }
          : { kind: 'sprite', asset, radius: visual.radius, tint: visual.tint, additive: visual.additive };
        break;
      }
    }
    if (!particles[id]) unavailable.push({ id, root, errors });
  }
}
await writeFile(join(destination, 'catalog.json'), JSON.stringify(particles, null, 2));
console.log(JSON.stringify({
  directModels: [...modelIds].filter((id) => exported.get(id) === null).length,
  particleVisuals: Object.keys(particles).length,
  unavailable,
}, null, 2));
if (![...exported.values()].includes(null)) process.exitCode = 1;
