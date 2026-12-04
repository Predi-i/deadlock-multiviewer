import { copyFile, mkdir, readFile, readdir, rename, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'

const skinLimit = 256
const influenceLimit = 4
const [source, destination] = process.argv.slice(2).map(path => resolve(path))
if (!source || !destination) {
    throw new Error('Usage: node tools/normalize-hero-skins.mjs <input-dir> <output-dir>')
}

function decodeGlb(glb) {
    const jsonLength = glb.readUInt32LE(12)
    const binStart = 20 + jsonLength
    const binLength = glb.readUInt32LE(binStart)
    if (glb.readUInt32LE(0) !== 0x46546c67 || glb.readUInt32LE(4) !== 2 ||
        glb.readUInt32LE(16) !== 0x4e4f534a || glb.readUInt32LE(binStart + 4) !== 0x004e4942 ||
        binStart + 8 + binLength !== glb.length) {
        throw new Error('Expected a GLB 2.0 with one JSON and one BIN chunk')
    }
    return [JSON.parse(glb.toString('utf8', 20, binStart)), glb.subarray(binStart + 8)]
}

function encodeGlb(json, bin) {
    const encoded = Buffer.from(JSON.stringify(json))
    const paddedLength = (encoded.length + 3) & ~3
    const prefix = Buffer.alloc(20 + paddedLength + 8, 0x20)
    prefix.writeUInt32LE(0x46546c67, 0)
    prefix.writeUInt32LE(2, 4)
    prefix.writeUInt32LE(prefix.length + bin.length, 8)
    prefix.writeUInt32LE(paddedLength, 12)
    prefix.writeUInt32LE(0x4e4f534a, 16)
    encoded.copy(prefix, 20)
    prefix.writeUInt32LE(bin.length, 20 + paddedLength)
    prefix.writeUInt32LE(0x004e4942, 24 + paddedLength)
    return Buffer.concat([prefix, bin])
}

function access(json, bin, index, componentType, type, elementSize) {
    const accessor = json.accessors[index]
    const view = json.bufferViews[accessor.bufferView]
    if (accessor.componentType !== componentType || accessor.type !== type ||
        accessor.normalized || accessor.sparse || view.buffer !== 0) {
        throw new Error(`Unsupported skin accessor layout at ${index}`)
    }
    const start = (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0)
    const stride = view.byteStride ?? elementSize
    return {
        accessor,
        element: row => bin.subarray(start + row * stride, start + row * stride + elementSize),
    }
}

function skinAttributes(json, bin) {
    const groups = new Map()
    for (const mesh of json.meshes) {
        for (const { attributes } of mesh.primitives) {
            if (attributes.JOINTS_0 === undefined) continue
            const key = attributes.JOINTS_0
            const pair = (joints, weights) => ({
                joints: access(json, bin, joints, 5123, 'VEC4', 8),
                weights: access(json, bin, weights, 5126, 'VEC4', 16),
            })
            if (!groups.has(key)) {
                groups.set(key, {
                    primary: pair(attributes.JOINTS_0, attributes.WEIGHTS_0),
                    secondary: attributes.JOINTS_1 === undefined ? undefined : pair(attributes.JOINTS_1, attributes.WEIGHTS_1),
                    primitives: [],
                })
            }
            groups.get(key).primitives.push(attributes)
        }
    }
    return [...groups.values()]
}

function readInfluences(group, row, jointCount) {
    const influences = new Map()
    for (const pair of [group.primary, group.secondary]) {
        if (!pair) continue
        const joints = pair.joints.element(row)
        const weights = pair.weights.element(row)
        for (let lane = 0; lane < influenceLimit; lane++) {
            const weight = weights.readFloatLE(lane * 4)
            if (!(weight > 0) || !Number.isFinite(weight)) continue
            const joint = joints.readUInt16LE(lane * 2)
            if (joint >= jointCount) throw new Error(`Skin weights refer to invalid joint ${joint}`)
            influences.set(joint, (influences.get(joint) ?? 0) + weight)
        }
    }
    return [...influences].sort((a, b) => b[1] - a[1] || a[0] - b[0])
}

function normalize(json, bin) {
    if (!json.skins?.length) return null
    if (json.skins.length !== 1) throw new Error('Expected one skin in a hero export')
    const skin = json.skins[0]
    const original = skin.joints.length
    const groups = skinAttributes(json, bin)
    if (original <= skinLimit && groups.every(group => !group.secondary)) return null

    const totals = new Float64Array(original)
    for (const group of groups) {
        const count = group.primary.joints.accessor.count
        for (let row = 0; row < count; row++) {
            for (const [joint, weight] of readInfluences(group, row, original).slice(0, influenceLimit)) {
                totals[joint] += weight
            }
        }
    }
    const kept = [...totals.keys()].filter(index => totals[index] > 0)
        .sort((a, b) => totals[b] - totals[a] || a - b).slice(0, skinLimit).sort((a, b) => a - b)
    if (kept.length === 0) throw new Error('The hero skin contains no positive weights')
    const byNode = new Map(skin.joints.map((node, index) => [node, index]))
    const parents = new Map()
    for (const [index, node] of json.nodes.entries()) {
        for (const child of node.children ?? []) parents.set(child, index)
    }
    const remap = new Map(kept.map((index, compact) => [index, compact]))
    const compactParent = skin.joints.map((node, index) => {
        let current = index
        while (current !== undefined || node !== undefined) {
            if (remap.has(current)) return remap.get(current)
            node = parents.get(node)
            current = byNode.get(node)
        }
        return undefined
    })

    for (const group of groups) {
        const count = group.primary.joints.accessor.count
        for (let row = 0; row < count; row++) {
            const weightsByJoint = new Map()
            const influences = readInfluences(group, row, original)
            const fallback = influences.map(([index]) => compactParent[index]).find(index => index !== undefined) ?? 0
            for (const [index, weight] of influences) {
                const joint = compactParent[index] ?? fallback
                weightsByJoint.set(joint, (weightsByJoint.get(joint) ?? 0) + weight)
            }
            if (weightsByJoint.size === 0) weightsByJoint.set(0, 1)
            const ranked = [...weightsByJoint].sort((a, b) => b[1] - a[1] || a[0] - b[0]).slice(0, influenceLimit)
            const sum = ranked.reduce((total, [, weight]) => total + weight, 0)
            const joints = group.primary.joints.element(row)
            const weights = group.primary.weights.element(row)
            for (let lane = 0; lane < influenceLimit; lane++) {
                const [index, weight] = ranked[lane] ?? [0, 0]
                joints.writeUInt16LE(index, lane * 2)
                weights.writeFloatLE(weight / sum, lane * 4)
            }
        }
        for (const attributes of group.primitives) {
            delete attributes.JOINTS_1
            delete attributes.WEIGHTS_1
        }
    }

    const inverseBind = access(json, bin, skin.inverseBindMatrices, 5126, 'MAT4', 64)
    for (const [compact, original] of kept.entries()) {
        inverseBind.element(original).copy(inverseBind.element(compact))
    }
    inverseBind.accessor.count = kept.length
    skin.joints = kept.map(index => skin.joints[index])
    return [original, kept.length]
}

await mkdir(destination, { recursive: true })
for (const name of (await readdir(source)).filter(name => /^\d+\.glb$/i.test(name))) {
    const input = join(source, name)
    const output = join(destination, name)
    try {
        const [json, bin] = decodeGlb(await readFile(input))
        const result = normalize(json, bin)
        if (result) {
            const temporary = `${output}.normalizing`
            await writeFile(temporary, encodeGlb(json, bin), { flag: 'wx' })
            await rename(temporary, output)
            console.log(`${name}: ${result[0]} → ${result[1]} joints`)
        } else if (input !== output) {
            await copyFile(input, output)
        }
    } catch (error) {
        throw new Error(`${name}: ${error.message}`, { cause: error })
    }
}
