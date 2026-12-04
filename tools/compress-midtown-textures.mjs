import { access, copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { basename, dirname, join, resolve } from 'node:path';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const [gltf, output, texconv] = process.argv.slice(2);
if (!gltf || !output || !texconv) {
  throw new Error('Usage: node tools/compress-midtown-textures.mjs <input .gltf> <output folder> <texconv.exe>');
}
const run = promisify(execFile);
const doc = JSON.parse(await readFile(gltf, 'utf8'));
const textureDir = join(output, 'textures');
await mkdir(textureDir, { recursive: true });

for (const color of [true, false]) {
  const sources = [...new Set(doc.images.map((image) => image.uri))]
    .filter((name) => basename(name).startsWith('512-') === color);
  for (let i = 0; i < sources.length; i += 28) {
    const chunk = sources.slice(i, i + 28);
    const present = await Promise.all(chunk.map((name) => access(join(
      textureDir, basename(name).replace(/\.png$/i, '.dds'),
    )).then(() => true, () => false)));
    const files = chunk.filter((_, n) => !present[n]).map((name) => resolve(dirname(gltf), name));
    if (!files.length) continue;
    await run(texconv, [
      '-nologo', '-f', color ? 'BC7_UNORM_SRGB' : 'BC7_UNORM', '-m', '0',
      '-bc', 'q', '-y', '-o', textureDir, ...files,
    ], { windowsHide: true });
  }
}
for (const image of doc.images) {
  image.uri = 'textures/' + basename(image.uri).replace(/\.png$/i, '.dds');
  await access(join(output, image.uri));
}
for (const buffer of doc.buffers) {
  await copyFile(resolve(dirname(gltf), buffer.uri), join(output, basename(buffer.uri)));
  buffer.uri = basename(buffer.uri);
}
await writeFile(join(output, basename(gltf)), JSON.stringify(doc));
console.log(`Compressed and checked all ${doc.images.length} Midtown textures`);
