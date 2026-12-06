import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { promisify } from 'node:util';

const [exr, output, ffmpeg, texconv] = process.argv.slice(2);
if (!exr || !output || !ffmpeg || !texconv) {
  throw new Error('Usage: node tools/prepare-director-lightmap.mjs <irradiance.exr> <output folder> <ffmpeg.exe> <texconv.exe>');
}
await mkdir(output, { recursive: true });
const staging = await mkdtemp(join(resolve(output), 'irradiance-work-'));
const run = promisify(execFile);
const size = 4096;
const decoded = await run(ffmpeg, [
  '-hide_banner', '-loglevel', 'error', '-i', exr,
  '-vf', `scale=${size}:${size}:flags=area,format=gbrpf32le`,
  '-frames:v', '1', '-f', 'rawvideo', '-',
], { encoding: 'buffer', maxBuffer: size * size * 12 + 65536, windowsHide: true });
const raw = decoded.stdout;
if (raw.length !== size * size * 12) throw new Error('Incomplete irradiance texture');
const source = new Float32Array(raw.buffer, raw.byteOffset, raw.byteLength / 4);
const plane = size * size;
// Source's irradiance atlas uses normalized scene radiance. Match the intensity
// scale of Multiviewer's other physically lit materials.
const radiantScale = 4200;
const rows = [];
for (let y = 0; y < size; y++) {
  const values = [Buffer.alloc(size), Buffer.alloc(size), Buffer.alloc(size), Buffer.alloc(size)];
  for (let x = 0; x < size; x++) {
    const index = y * size + x;
    const r = Math.max(0, source[index + plane * 2]) * radiantScale;
    const g = Math.max(0, source[index]) * radiantScale;
    const b = Math.max(0, source[index + plane]) * radiantScale;
    const peak = Math.max(r, g, b);
    if (!(peak > 1e-20) || !Number.isFinite(peak)) continue;
    const exponent = Math.floor(Math.log2(peak)) + 1;
    const scale = 256 * 2 ** -exponent;
    values[0][x] = Math.floor(r * scale);
    values[1][x] = Math.floor(g * scale);
    values[2][x] = Math.floor(b * scale);
    values[3][x] = exponent + 128;
  }
  rows.push(Buffer.from([2, 2, size >> 8, size & 255]));
  for (const channel of values) {
    for (let start = 0; start < size; start += 128) {
      rows.push(Buffer.from([Math.min(128, size - start)]), channel.subarray(start, start + 128));
    }
  }
}
const hdr = join(staging, 'lightmap.hdr');
await writeFile(hdr, [
  Buffer.from(`#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y ${size} +X ${size}\n`),
  ...rows,
]);
await run(texconv, [
  '-nologo', '-f', 'BC6H_UF16', '-m', '1', '-bc', 'q', '-y', '-o', resolve(output), hdr,
], { windowsHide: true });
console.log(join(resolve(output), 'lightmap.dds'));
