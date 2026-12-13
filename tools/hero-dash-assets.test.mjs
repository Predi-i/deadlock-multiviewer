import assert from 'node:assert/strict'
import { closeSync, existsSync, openSync, readdirSync, readSync } from 'node:fs'
import test from 'node:test'

const assets = new URL('../native/assets/', import.meta.url)
const heroes = new URL('heroes/', assets)

function read(file, offset, length) {
    const bytes = Buffer.alloc(length)
    assert.equal(readSync(file, bytes, 0, length, offset), length)
    return bytes
}

function checkHero(path) {
    const file = openSync(path, 'r')
    try {
        const header = read(file, 0, 20)
        assert.equal(header.readUInt32LE(0), 0x46546c67)
        assert.equal(header.readUInt32LE(4), 2)
        const jsonLength = header.readUInt32LE(12)
        const gltf = JSON.parse(read(file, 20, jsonLength))
        const binaryStart = 28 + jsonLength
        assert.ok(gltf.meshes.some(mesh => mesh.primitives.some(primitive =>
            gltf.accessors[primitive.attributes.POSITION]?.count > 0)))

        const parents = new Map()
        for (const [index, node] of gltf.nodes.entries()) {
            for (const child of node.children ?? []) {
                parents.set(child, index)
            }
        }
        const joints = new Set(gltf.skins.flatMap(skin => skin.joints))
        const jointCounts = new Map()
        for (const joint of joints) {
            for (let node = joint; node !== undefined; node = parents.get(node)) {
                jointCounts.set(node, (jointCounts.get(node) ?? 0) + 1)
            }
        }
        const bodyRoots = new Set([...jointCounts]
            .filter(([, count]) => count > joints.size / 2)
            .map(([index]) => index))

        for (const animation of gltf.animations) {
            // These are the authored dash clips and the runtime's locomotion fallbacks.
            if (!/^dash_|^(forward|air|back|left|right|idle)$/.test(animation.name)) continue
            for (const { target, sampler: samplerIndex } of animation.channels) {
                if (target.path !== 'scale' || !bodyRoots.has(target.node)) continue
                const sampler = animation.samplers[samplerIndex]
                const accessor = gltf.accessors[sampler.output]
                const view = gltf.bufferViews[accessor.bufferView]
                assert.equal(accessor.componentType, 5126)
                assert.equal(accessor.type, 'VEC3')
                const stride = view.byteStride ?? 12
                const offset = binaryStart + (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0)
                const bytes = read(file, offset, (accessor.count - 1) * stride + 12)
                const cubic = sampler.interpolation === 'CUBICSPLINE'
                for (let index = cubic ? 1 : 0; index < accessor.count; index += cubic ? 3 : 1) {
                    for (let axis = 0; axis < 3; axis++) {
                        const scale = bytes.readFloatLE(index * stride + axis * 4)
                        assert.ok(Number.isFinite(scale) && Math.abs(scale) >= 0.001,
                            `${path.pathname} ${animation.name} ${gltf.nodes[target.node].name} scale at key ${index}`)
                    }
                }
            }
        }
        return new Set(gltf.animations.filter(animation => animation.channels.some(({ target }) =>
            target.path !== 'weights')).map(animation => animation.name))
    } finally {
        closeSync(file)
    }
}

test('dash and fallback clips preserve the skinned body across the exported roster', {
    skip: !existsSync(heroes) && 'requires the locally exported hero assets',
}, () => {
    const models = readdirSync(heroes).filter(name => /^\d+\.glb$/.test(name))
    assert.ok(models.length > 0)
    for (const name of models) {
        const detailed = checkHero(new URL(name, heroes))
        const lod = new URL(`heroes-lod/${name}`, assets)
        if (existsSync(lod)) {
            const grid = checkHero(lod)
            assert.deepEqual([...detailed].filter(clip => !grid.has(clip)), [], `${name} Grid clips`)
        }
    }
})
