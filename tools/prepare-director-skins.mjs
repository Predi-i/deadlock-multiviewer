import { readdir, readFile, rename, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

const directory = process.argv[2]
if (!directory) throw new Error('Usage: node tools/prepare-director-skins.mjs <hero_asset_directory>')

const sourceTypes = new Map([
    [5121, [1, 'readUInt8', 255]],
    [5123, [2, 'readUInt16LE', 65535]],
    [5126, [4, 'readFloatLE', 1]],
])

async function normalize(path) {
    const source = await readFile(path)
    if (source.toString('ascii', 0, 4) !== 'glTF') throw new Error(`Invalid hero GLB: ${path}`)
    const jsonEnd = 20 + source.readUInt32LE(12)
    const document = JSON.parse(source.toString('utf8', 20, jsonEnd))
    if (document.asset.extras?.directorSkin || !document.skins?.length) return false
    const binary = source.subarray(jsonEnd + 8)
    const buffers = [binary]
    let length = binary.length

    function reader(index, components) {
        const accessor = document.accessors[index]
        const view = document.bufferViews[accessor.bufferView]
        const [width, read, max] = sourceTypes.get(accessor.componentType)
        const stride = view.byteStride ?? components * width
        const base = (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0)
        return {
            count: accessor.count,
            get: (row, column) => binary[read](base + row * stride + column * width) / (accessor.normalized ? max : 1),
        }
    }

    function attach(buffer, componentType, type, count, target) {
        const bufferView = document.bufferViews.push({ buffer: 0, byteLength: buffer.length, byteOffset: length, target }) - 1
        buffers.push(buffer)
        length += buffer.length
        return document.accessors.push({ bufferView, componentType, count, type }) - 1
    }

    let lost = 0
    let total = 0
    for (const [skinIndex, skin] of document.skins.entries()) {
        const nodeIndices = document.nodes.flatMap((node, i) => node.skin === skinIndex ? [i] : [])
        const meshIndices = new Set(nodeIndices.map(i => document.nodes[i].mesh))
        const primitives = [...meshIndices].flatMap(i => document.meshes[i].primitives).filter(p => p.attributes.JOINTS_0 !== undefined)
        if (!primitives.length) continue
        const influence = new Float64Array(skin.joints.length)

        const streams = primitives.map(primitive => {
            const attributes = primitive.attributes
            const joints = [reader(attributes.JOINTS_0, 4)]
            const weights = [reader(attributes.WEIGHTS_0, 4)]
            if (attributes.JOINTS_1 !== undefined) {
                joints.push(reader(attributes.JOINTS_1, 4))
                weights.push(reader(attributes.WEIGHTS_1, 4))
            }
            return { primitive, joints, weights }
        })
        for (const { joints, weights } of streams) {
            for (let set = 0; set < joints.length; set++) for (let i = 0; i < joints[0].count; i++) {
                for (let j = 0; j < 4; j++) influence[joints[set].get(i, j)] += weights[set].get(i, j)
            }
        }
        const kept = [...influence.keys()].sort((a, b) => influence[b] - influence[a]).slice(0, 256)
        const remap = new Map(kept.map((joint, i) => [joint, i]))
        const parents = new Map(document.nodes.flatMap((node, i) => (node.children ?? []).map(child => [child, i])))
        const originalIndices = new Map(skin.joints.map((node, i) => [node, i]))
        const fullMap = skin.joints.map((node, i) => {
            if (remap.has(i)) return remap.get(i)
            for (let ancestor = parents.get(node); ancestor !== undefined; ancestor = parents.get(ancestor)) {
                const index = originalIndices.get(ancestor)
                if (remap.has(index)) return remap.get(index)
            }
            return 0
        })
        if (skin.inverseBindMatrices !== undefined) {
            const old = reader(skin.inverseBindMatrices, 16)
            const matrices = Buffer.alloc(kept.length * 64)
            kept.forEach((bone, i) => {
                for (let j = 0; j < 16; j++) matrices.writeFloatLE(old.get(bone, j), i * 64 + j * 4)
            })
            skin.inverseBindMatrices = attach(matrices, 5126, 'MAT4', kept.length)
        }
        skin.joints = kept.map(joint => skin.joints[joint])

        for (const { primitive, joints, weights } of streams) {
            const count = joints[0].count
            const outJoints = Buffer.alloc(count * 8)
            const outWeights = Buffer.alloc(count * 16)
            for (let i = 0; i < count; i++) {
                const influences = new Map()
                for (let set = 0; set < joints.length; set++) for (let j = 0; j < 4; j++) {
                    const joint = joints[set].get(i, j)
                    const weight = weights[set].get(i, j)
                    if (weight <= 0) continue
                    const mapped = fullMap[joint]
                    total += weight
                    if (!remap.has(joint)) lost += weight
                    influences.set(mapped, (influences.get(mapped) ?? 0) + weight)
                }
                const strongest = [...influences].sort((a, b) => b[1] - a[1]).slice(0, 4)
                if (!strongest.length) strongest.push([0, 1])
                const sum = strongest.reduce((s, [, weight]) => s + weight, 0)
                for (const [j, [joint, weight]] of strongest.entries()) {
                    outJoints.writeUInt16LE(joint, i * 8 + j * 2)
                    outWeights.writeFloatLE(weight / sum, i * 16 + j * 4)
                }
            }
            primitive.attributes.JOINTS_0 = attach(outJoints, 5123, 'VEC4', count, 34962)
            primitive.attributes.WEIGHTS_0 = attach(outWeights, 5126, 'VEC4', count, 34962)
            delete primitive.attributes.JOINTS_1
            delete primitive.attributes.WEIGHTS_1
        }
    }
    document.asset.extras = { ...document.asset.extras, directorSkin: true }
    document.buffers[0].byteLength = length
    const json = Buffer.from(JSON.stringify(document))
    const padded = Math.ceil(json.length / 4) * 4
    const header = Buffer.alloc(20 + padded + 8, 0x20)
    source.copy(header, 0, 0, 12)
    header.writeUInt32LE(header.length + length, 8)
    header.writeUInt32LE(padded, 12)
    header.writeUInt32LE(0x4e4f534a, 16)
    json.copy(header, 20)
    header.writeUInt32LE(length, 20 + padded)
    header.writeUInt32LE(0x004e4942, 24 + padded)
    const temporary = `${path}.director-tmp`
    await writeFile(temporary, Buffer.concat([header, ...buffers]))
    await rename(temporary, path)
    return 100 * lost / (total || 1)
}

for (const filename of (await readdir(directory)).filter(filename => /^\d+\.glb$/.test(filename))) {
    const adjusted = await normalize(join(directory, filename))
    if (adjusted !== false) console.log(`${filename}: ${adjusted.toFixed(2)}% of source weights reassigned to retained bones`)
}
