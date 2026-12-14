import { openSync, readSync, closeSync, readFileSync } from 'node:fs';
import { join, basename } from 'node:path';
import { strict as assert } from 'node:assert';
import { classifyWorldClips, previewClips } from './world-clips.mjs';

const [assets] = process.argv.slice(2);
if (!assets) throw new Error('Usage: node tools/audit-world-clips.mjs <assets>');
const models = JSON.parse(readFileSync(new URL('./world-models.json', import.meta.url), 'utf8'));
function inventory(path) {
  const fd = openSync(path, 'r');
  try {
    const header = Buffer.alloc(20);
    assert.equal(readSync(fd, header), header.length);
    assert.equal(header.readUInt32LE(0), 0x46546c67);
    const bytes = Buffer.alloc(header.readUInt32LE(12));
    assert.equal(readSync(fd, bytes), bytes.length);
    const doc = JSON.parse(bytes);
    const clips = doc.animations ?? [];
    const roles = classifyWorldClips(clips);
    const preview = previewClips(clips).map((clip) => clip.name);
    const names = clips.map((clip) => clip.name);
    return {
      skins: doc.skins?.length ?? 0,
      roles: Object.fromEntries(Object.entries(roles).map(([role, indices]) =>
        [role, indices.map((i) => names[i])])),
      names, preview, unused: names.filter((name) => !preview.includes(name)),
    };
  } finally { closeSync(fd); }
}
for (const model of models) {
  const name = basename(model, '.vmdl');
  const root = join(assets, 'combat', 'world-models', name);
  const full = inventory(join(root, name + '.glb'));
  const grid = inventory(join(root, name + '-grid.glb'));
  console.log(JSON.stringify({ model, full, grid }));
}
