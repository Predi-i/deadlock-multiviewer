import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, join } from 'node:path'

const [input, output, cellArgument, surfaceDirectory, collisionPath] = process.argv.slice(2)
const cellSize = Number(cellArgument)
if (!input || !output || !Number.isInteger(cellSize) || cellSize < 256) {
    throw new Error('Usage: node tools/prepare-director-map.mjs <source.glb> <output.glb> <cell_size> [surface_directory] [collision_file]')
}

const source = await readFile(input)
if (source.toString('ascii', 0, 4) !== 'glTF' || source.readUInt32LE(4) !== 2) throw new Error('Expected glTF 2.0')
const jsonEnd = 20 + source.readUInt32LE(12)
const document = JSON.parse(source.toString('utf8', 20, jsonEnd))
const binaryOffset = jsonEnd + 8
const [{ primitives: [primitive] }] = document.meshes
const bytesAt = (index, type, shape, width) => {
    const accessor = document.accessors[index]
    const view = document.bufferViews[accessor.bufferView]
    if (accessor.componentType !== type || accessor.type !== shape || view.byteStride || accessor.sparse) {
        throw new Error(`Unsupported accessor ${index}`)
    }
    const start = binaryOffset + (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0)
    return source.subarray(start, start + accessor.count * width)
}
const positions = bytesAt(primitive.attributes.POSITION, 5126, 'VEC3', 12)
const colors = bytesAt(primitive.attributes.COLOR_0, 5121, 'VEC4', 4)
const indices = bytesAt(primitive.indices, 5125, 'SCALAR', 4)
if (collisionPath) {
    const vertexCount = indices.length / 4
    const buffer = Buffer.allocUnsafe(8 + vertexCount * 6)
    buffer.write('DLC1', 0)
    buffer.writeUInt32LE(vertexCount / 3, 4)
    for (let i = 0; i < vertexCount; i++) {
        const index = indices.readUInt32LE(i * 4)
        for (let a = 0; a < 3; a++) {
            const value = Math.round(positions.readFloatLE(index * 12 + a * 4))
            if (value < -32768 || value > 32767) throw new Error('Midtown collision exceeds the supported coordinate range')
            buffer.writeInt16LE(value, 8 + i * 6 + a * 2)
        }
    }
    await mkdir(dirname(collisionPath), { recursive: true })
    await writeFile(collisionPath, buffer)
}
const cells = new Map()
const surfaces = ['paving', 'brick', 'grass', 'stone']
const textureSize = [270, 420, 290, 430]

for (let offset = 0; offset < indices.length; offset += 12) {
    const a = indices.readUInt32LE(offset) * 12
    const b = indices.readUInt32LE(offset + 4) * 12
    const c = indices.readUInt32LE(offset + 8) * 12
    const x = Math.floor((positions.readFloatLE(a) + positions.readFloatLE(b) + positions.readFloatLE(c)) / (3 * cellSize))
    const y = Math.floor((positions.readFloatLE(a + 4) + positions.readFloatLE(b + 4) + positions.readFloatLE(c + 4)) / (3 * cellSize))
    const ux = positions.readFloatLE(b) - positions.readFloatLE(a)
    const uy = positions.readFloatLE(b + 4) - positions.readFloatLE(a + 4)
    const uz = positions.readFloatLE(b + 8) - positions.readFloatLE(a + 8)
    const vx = positions.readFloatLE(c) - positions.readFloatLE(a)
    const vy = positions.readFloatLE(c + 4) - positions.readFloatLE(a + 4)
    const vz = positions.readFloatLE(c + 8) - positions.readFloatLE(a + 8)
    const nz = ux * vy - uy * vx
    const normalLength = Math.hypot(uy * vz - uz * vy, uz * vx - ux * vz, nz)
    const [red, green, blue] = colors.subarray(a / 3, a / 3 + 3)
    let surface = 0
    if (surfaceDirectory) {
        if (nz < -normalLength * 0.62) surface = 3
        else if (Math.abs(nz) < normalLength * 0.62) surface = red > green * 1.03 && red > blue * 1.10 ? 1 : 3
        else if (green > red * 1.03 && green > blue * 1.09) surface = 2
    }
    const key = `${x},${y},${surface}`
    if (!cells.has(key)) cells.set(key, { surface, vertices: [] })
    cells.get(key).vertices.push(a, b, c)
}

const gltf = {
    asset: { version: '2.0', generator: 'Deadlock Multiviewer map preparation' },
    scene: 0, scenes: [{ nodes: [] }], nodes: [], meshes: [], accessors: [], bufferViews: [], buffers: [],
    materials: [{ name: 'Midtown surface colors', pbrMetallicRoughness: { metallicFactor: 0, roughnessFactor: 0.94 } }],
}
const outputBuffers = []
let bufferLength = 0
function pushBuffer(buffer, target) {
    const bufferView = gltf.bufferViews.length
    gltf.bufferViews.push({ buffer: 0, byteOffset: bufferLength, byteLength: buffer.length, target })
    bufferLength += buffer.length
    outputBuffers.push(buffer)
    const padding = (4 - (bufferLength % 4)) % 4
    if (padding) { outputBuffers.push(Buffer.alloc(padding)); bufferLength += padding }
    return bufferView
}
function attach(buffer, componentType, type, count, properties = {}) {
    const bufferView = pushBuffer(buffer, 34962)
    return gltf.accessors.push({ bufferView, componentType, type, count, ...properties }) - 1
}

if (surfaceDirectory) {
    gltf.images = await Promise.all(surfaces.map(async name => ({ name, bytes: await readFile(join(surfaceDirectory, `${name}.png`)) })))
    gltf.images = gltf.images.map(({ name, bytes }) => ({ name, mimeType: 'image/png', bufferView: pushBuffer(bytes) }))
    gltf.textures = gltf.images.map((_, source) => ({ source, sampler: 0 }))
    gltf.samplers = [{ magFilter: 9729, minFilter: 9987, wrapS: 10497, wrapT: 10497 }]
    gltf.materials = surfaces.map((name, index) => ({ name, pbrMetallicRoughness: {
        baseColorTexture: { index }, metallicFactor: 0, roughnessFactor: 0.90,
    } }))
}

for (const [key, { surface, vertices }] of cells) {
    const count = vertices.length
    const vertexBuffer = Buffer.allocUnsafe(count * 12)
    const normalBuffer = Buffer.allocUnsafe(count * 12)
    const colorBuffer = Buffer.allocUnsafe(count * 4)
    const uvBuffer = surfaceDirectory ? Buffer.allocUnsafe(count * 8) : null
    const min = [Infinity, Infinity, Infinity]
    const max = [-Infinity, -Infinity, -Infinity]
    for (let i = 0; i < count; i++) {
        const src = vertices[i]
        for (let axis = 0; axis < 3; axis++) {
            const value = positions.readFloatLE(src + axis * 4)
            min[axis] = Math.min(min[axis], value)
            max[axis] = Math.max(max[axis], value)
            vertexBuffer.writeFloatLE(value, i * 12 + axis * 4)
        }
        const color = src / 3
        colors.copy(colorBuffer, i * 4, color, color + 4)
        if (uvBuffer) for (let channel = 0; channel < 3; channel++) {
            const value = colorBuffer[i * 4 + channel]
            colorBuffer[i * 4 + channel] = Math.round(108 + value * 0.57)
        }
    }
    for (let base = 0; base < vertexBuffer.length; base += 36) {
        const ux = vertexBuffer.readFloatLE(base + 12) - vertexBuffer.readFloatLE(base)
        const uy = vertexBuffer.readFloatLE(base + 16) - vertexBuffer.readFloatLE(base + 4)
        const uz = vertexBuffer.readFloatLE(base + 20) - vertexBuffer.readFloatLE(base + 8)
        const vx = vertexBuffer.readFloatLE(base + 24) - vertexBuffer.readFloatLE(base)
        const vy = vertexBuffer.readFloatLE(base + 28) - vertexBuffer.readFloatLE(base + 4)
        const vz = vertexBuffer.readFloatLE(base + 32) - vertexBuffer.readFloatLE(base + 8)
        const x = uy * vz - uz * vy, y = uz * vx - ux * vz, z = ux * vy - uy * vx
        const length = Math.hypot(x, y, z) || 1
        const horizontal = Math.abs(z) >= Math.max(Math.abs(x), Math.abs(y))
        const uAxis = horizontal || Math.abs(y) >= Math.abs(x) ? 0 : 4
        const vAxis = horizontal ? 4 : 8
        const uvScale = textureSize[surface]
        for (let offset = base; offset < base + 36; offset += 12) {
            normalBuffer.writeFloatLE(x / length, offset)
            normalBuffer.writeFloatLE(y / length, offset + 4)
            normalBuffer.writeFloatLE(z / length, offset + 8)
            if (uvBuffer) {
                const uvOffset = offset / 12 * 8
                uvBuffer.writeFloatLE(vertexBuffer.readFloatLE(offset + uAxis) / uvScale, uvOffset)
                uvBuffer.writeFloatLE(-vertexBuffer.readFloatLE(offset + vAxis) / uvScale, uvOffset + 4)
            }
        }
    }
    const POSITION = attach(vertexBuffer, 5126, 'VEC3', count, { min, max })
    const NORMAL = attach(normalBuffer, 5126, 'VEC3', count)
    const COLOR_0 = attach(colorBuffer, 5121, 'VEC4', count, { normalized: true })
    const attributes = { POSITION, NORMAL, COLOR_0 }
    if (uvBuffer) attributes.TEXCOORD_0 = attach(uvBuffer, 5126, 'VEC2', count)
    const mesh = gltf.meshes.push({ primitives: [{ attributes, material: surface }] }) - 1
    gltf.scenes[0].nodes.push(gltf.nodes.push({ mesh, name: key }) - 1)
}

gltf.buffers.push({ byteLength: bufferLength })
const json = JSON.stringify(gltf)
const jsonSize = Buffer.byteLength(json)
const paddedSize = Math.ceil(jsonSize / 4) * 4
const header = Buffer.alloc(20 + paddedSize + 8, 0x20)
header.write('glTF', 0)
header.writeUInt32LE(2, 4)
header.writeUInt32LE(header.length + bufferLength, 8)
header.writeUInt32LE(paddedSize, 12)
header.write('JSON', 16)
header.write(json, 20)
header.writeUInt32LE(bufferLength, 20 + paddedSize)
header.writeUInt32LE(0x004e4942, 24 + paddedSize)
await mkdir(dirname(output), { recursive: true })
await writeFile(output, Buffer.concat([header, ...outputBuffers]))
console.log(`${cells.size} map chunks, ${indices.length / 12} triangles, ${Math.round(bufferLength / 1048576)} MiB`)
