import { execFileSync } from 'node:child_process';
import { copyFile, mkdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const [viewer, gameArchive, workDir, nodeDeps, manifestArg, outArg] = process.argv.slice(2);
if (!nodeDeps) {
  throw new Error(
    'Usage: export-pickup-assets <Source2Viewer-CLI.exe> <pak01_dir.vpk> <work-dir> <node-deps-dir> [manifest.json] [output-dir]',
  );
}

const root = dirname(fileURLToPath(import.meta.url));
const manifestPath = resolve(manifestArg ?? join(root, 'pickup-assets.json'));
const outDir = resolve(outArg ?? join(root, '..', 'native', 'assets', 'combat', 'pickups'));
const prepareScript = join(root, 'prepare-world-model.mjs');
const manifest = JSON.parse(await readFile(manifestPath, 'utf8'));

await rm(workDir, { recursive: true, force: true });
await mkdir(join(outDir, 'models'), { recursive: true });
await mkdir(join(outDir, 'textures'), { recursive: true });

const report = { models: {}, textures: {} };

for (const [key, vmdl] of Object.entries(manifest.models ?? {})) {
  const work = join(workDir, 'models', key);
  const targetDir = join(outDir, 'models', key);
  await mkdir(work, { recursive: true });
  await mkdir(targetDir, { recursive: true });

  const fullGlb = join(targetDir, `${key}.glb`);
  const gridGlb = join(targetDir, `${key}-grid.glb`);
  const rawGlb = join(work, `${key}.glb`);
  const metaTxt = join(work, `${key}-data.txt`);
  execFileSync(viewer, [
    '-i', gameArchive, '-f', `${vmdl}_c`, '-o', rawGlb,
    '--gltf_export_format', 'glb', '--gltf_export_animations', '--gltf_textures_adapt', '-q',
  ], { stdio: 'inherit' });
  const data = execFileSync(viewer, ['-i', gameArchive, '-f', `${vmdl}_c`, '--block', 'DATA'], {
    encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
  });
  await writeFile(metaTxt, data, 'utf8');
  execFileSync(process.execPath, [prepareScript, rawGlb, metaTxt, fullGlb, gridGlb, nodeDeps], {
    stdio: 'inherit',
  });

  const buf = await readFile(fullGlb);
  const doc = JSON.parse(buf.toString('utf8', 20, 20 + buf.readUInt32LE(12)));
  const posAccessor = doc.accessors?.find((_, idx) =>
    doc.meshes?.some((m) => m.primitives?.some((p) => p.attributes?.POSITION === idx)));
  report.models[key] = {
    source: vmdl,
    min: posAccessor?.min ?? null,
    max: posAccessor?.max ?? null,
    animations: (doc.animations ?? []).map((a) => a.name),
  };
}

const extractedVtex = new Map();
for (const [filename, spec] of Object.entries(manifest.textures ?? {})) {
  const [vtex, seq] = spec.split('#');
  let extractDir = extractedVtex.get(vtex);
  if (!extractDir) {
    extractDir = join(workDir, 'textures', String(extractedVtex.size));
    await mkdir(extractDir, { recursive: true });
    execFileSync(viewer, ['-i', gameArchive, '-f', `${vtex}_c`, '-o', extractDir, '-d', '-q'], {
      stdio: 'inherit',
    });
    extractedVtex.set(vtex, extractDir);
  }
  const suffix = seq != null ? `_seq${seq}.png` : '.png';
  const decoded = join(extractDir, vtex.replace(/\.vtex$/i, suffix));
  await stat(decoded);
  await copyFile(decoded, join(outDir, 'textures', filename));
  report.textures[filename] = spec;
}

console.log(JSON.stringify(report, null, 2));
