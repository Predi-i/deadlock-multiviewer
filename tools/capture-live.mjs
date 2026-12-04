import { mkdir, open, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

const api = 'https://api.deadlock-api.com'
const entities = ['CCitadelPlayerController', 'CCitadelPlayerPawn', 'CCitadelGameRulesProxy', 'CCitadelTeam']
const combatTypes = new Map([
    [300, ['damage', { damage: 1, damageType: 3, victim: 6, inflictor: 7, attacker: 8, ability: 9, maxHp: 11, hp: 12, abilityId: 14, preDamage: 27, absorbed: 28 }]],
    [319, ['heroKilled', { victim: 1, inflictor: 2, attacker: 3, respawnReason: 6, team: 7, gold: 8, abilityId: 9, firstBlood: 10 }]],
    [323, ['bulletHit', { shotId: 1, pellet: 2, hitEntity: 3, weaponEntity: 4, predicted: 5 }]],
    [338, ['abilityNotify', { victimHandle: 1, attackerHandle: 2, abilityId: 3, statusImpact: 4, refresh: 5 }]],
    [345, ['currencyChanged', { slot: 1, currencyType: 2, source: 3, delta: 4, victimHandle: 6 }]],
    [353, ['respawn', { pawnHandle: 1, yaw: 2, reason: 3 }]],
    [360, ['itemTrade', { slot: 1, abilityId: 2, sell: 3, quickbuy: 4 }]],
    [365, ['importantAbility', { playerHandle: 1, casterHandle: 2, abilityName: 3 }]],
])

async function json(url) {
    const response = await fetch(url, { signal: AbortSignal.timeout(12_000) })
    if (!response.ok) throw new Error(`HTTP ${response.status} for ${new URL(url).pathname}`)
    return response.json()
}

async function fragment(url, retry = false) {
    const deadline = Date.now() + 30_000
    while (true) {
        const response = await fetch(url, { signal: AbortSignal.timeout(10_000) })
        if (response.ok) return Buffer.from(await response.arrayBuffer())
        await response.body?.cancel()
        if (!retry || ![404, 405].includes(response.status) || Date.now() >= deadline) {
            throw new Error(`Fragment ${new URL(url).pathname}: HTTP ${response.status}`)
        }
        await sleep(900)
    }
}

// Broadcast commands have a fixed 10-byte header. Packet bodies carry bit-packed message IDs
// and lengths. Keep the original fragment so messages outside the decoded set remain available.
function readFragment(bytes, visit) {
    let offset = 0
    let lastTick = 0
    while (offset < bytes.length) {
        if (offset + 10 > bytes.length) throw new Error('Truncated broadcast command header')
        const command = bytes[offset]
        const tick = bytes.readInt32LE(offset + 1)
        const length = bytes.readUInt32LE(offset + 6)
        const start = offset + 10
        offset = start + length
        if (offset > bytes.length) throw new Error(`Truncated broadcast command at tick ${tick}`)
        lastTick = Math.max(lastTick, tick)
        if (command === 7 || command === 8) readPacket(bytes.subarray(start, offset), tick, visit)
    }
    return lastTick
}

function readPacket(bytes, tick, visit) {
    let bit = 0
    const end = bytes.length * 8
    function bits(length) {
        if (bit + length > end) throw new Error(`Truncated packet at tick ${tick}`)
        let value = 0
        for (let i = 0; i < length; i++, bit++) value |= ((bytes[bit >> 3] >> (bit & 7)) & 1) << i
        return value >>> 0
    }

    function lengthVarint() {
        let length = 0
        for (let shift = 0; shift < 35; shift += 7) {
            const byte = bits(8)
            length |= (byte & 127) << shift
            if (!(byte & 128)) return length >>> 0
        }
        throw new Error(`Invalid message length at tick ${tick}`)
    }

    while (end - bit > 8) {
        const head = bits(6)
        const type = (head & 15) + bits([0, 4, 8, 28][head >> 4]) * 16
        const length = lengthVarint()
        if (bit + length * 8 > end) throw new Error(`Truncated message ${type} at tick ${tick}`)
        const readBody = () => {
            const body = Buffer.alloc(length)
            for (let i = 0; i < length; i++) body[i] = bits(8)
            return body
        }
        const next = bit + length * 8
        visit(type, tick, readBody)
        bit = next
    }
}

function protobuf(bytes) {
    let offset = 0
    const result = new Map()
    function varint() {
        let value = 0n
        for (let shift = 0n; shift < 70n && offset < bytes.length; shift += 7n) {
            const byte = bytes[offset++]
            value |= BigInt(byte & 127) << shift
            if (!(byte & 128)) return value
        }
        throw new Error('Truncated protobuf varint')
    }

    while (offset < bytes.length) {
        const tag = Number(varint())
        let value
        switch (tag & 7) {
            case 0: value = varint(); break
            case 1: value = bytes.readBigUInt64LE(offset); offset += 8; break
            case 2: {
                const length = Number(varint())
                value = bytes.subarray(offset, offset + length)
                offset += length
                break
            }
            case 5: value = bytes.readFloatLE(offset); offset += 4; break
            default: throw new Error(`Unsupported protobuf wire type ${tag & 7}`)
        }
        if (offset > bytes.length) throw new Error('Truncated protobuf field')
        result.set(tag >>> 3, value)
    }
    return result
}

function vector(payload) {
    if (!payload) return undefined
    const value = protobuf(payload)
    return [value.get(1) ?? 0, value.get(2) ?? 0, value.get(3) ?? 0]
}

function decodeShot(payload) {
    const value = protobuf(payload)
    const number = id => value.has(id) ? Number(value.get(id)) : undefined
    const signed = id => value.has(id) ? Number(BigInt.asIntN(32, value.get(id))) : undefined
    return {
        shootFrom: vector(value.get(1)), angles: vector(value.get(2)),
        shooter: signed(5), ability: signed(7), seed: number(4), spread: number(9),
        fromGun: Boolean(number(10) ?? 1), pelletOverride: number(11),
        aimAngles: vector(value.get(14)), weaponSubclass: number(15), shotNumber: number(16),
        shotId: number(19), muzzle: signed(24), abilityAsBullet: Boolean(number(25) ?? 0),
    }
}

function decodeCombat(type, tick, readBody) {
    const [event, mapping] = combatTypes.get(type)
    const fields = protobuf(readBody())
    const row = { tick, type: event }
    for (const [name, id] of Object.entries(mapping)) {
        const value = fields.get(id)
        if (typeof value === 'number') row[name] = value
        if (typeof value === 'bigint') row[name] = Number(value <= 0xffffffffn ? value : BigInt.asIntN(32, value))
        if (Buffer.isBuffer(value)) row[name] = value.toString('utf8')
    }
    if (type === 300 && fields.has(5)) row.origin = vector(fields.get(5))
    return JSON.stringify(row)
}

async function decodeSavedCombat(directory) {
    const manifest = JSON.parse(await readFile(join(directory, 'manifest.json'), 'utf8'))
    const file = await open(join(directory, 'combat.ndjson'), 'wx')
    let rows = 0
    try {
        for (const { filename } of manifest.fragments) {
            const combat = []
            readFragment(await readFile(join(directory, filename)), (type, tick, readBody) => {
                if (combatTypes.has(type)) combat.push(decodeCombat(type, tick, readBody))
            })
            if (combat.length) await file.writeFile(combat.join('\n') + '\n')
            rows += combat.length
        }
    } finally {
        await file.close()
    }
    console.log(`Decoded ${rows} combat and match events`)
}

async function captureEntities(table, broadcastUrl, directory, signal) {
    const params = new URLSearchParams({ broadcast_url: broadcastUrl, query: `SELECT * FROM ${table}` })
    const stats = { rows: 0, firstTick: null, lastTick: null }
    let file
    try {
        const response = await fetch(`${api}/v1/matches/demo/live/query?${params}`, {
            headers: { Accept: 'text/event-stream' }, signal,
        })
        if (!response.ok) throw new Error(`HTTP ${response.status}`)
        file = await open(join(directory, `${table}.ndjson`), 'wx')
        let pending = ''
        for await (const text of response.body.pipeThrough(new TextDecoderStream())) {
            pending += text
            const lines = pending.split('\n')
            pending = lines.pop()
            const batch = []
            for (const line of lines) {
                if (!line.startsWith('data:')) continue
                const row = JSON.parse(line.slice(5))
                if (row.error) throw new Error(`${row.status}: ${row.error}`)
                if (!Number.isInteger(row.tick)) continue
                stats.firstTick ??= row.tick
                stats.lastTick = row.tick
                stats.rows++
                batch.push(JSON.stringify(row))
            }
            if (batch.length) await file.writeFile(batch.join('\n') + '\n')
        }
    } catch (error) {
        if (!signal.aborted) stats.error = error.message
    } finally {
        await file?.close()
    }
    return stats
}

async function main() {
    const [matchId, target, fragmentCount, ...extra] = process.argv.slice(2)
    if (matchId === '--decode-combat' && target && !fragmentCount) {
        await decodeSavedCombat(resolve(target))
        return
    }
    const count = Number(fragmentCount)
    if (!/^\d+$/.test(matchId ?? '') || !target || !Number.isInteger(count) || count < 1 || count > 120 || extra.length) {
        throw new Error('Usage: node tools/capture-live.mjs <match_id> <new_capture_directory> <fragments: 1–120>')
    }
    const listed = await json(`${api}/v1/matches/live/urls`)
    const active = listed.find(match => String(match.match_id) === matchId)
    const broadcastUrl = (active ?? await json(`${api}/v1/matches/${matchId}/live/url`)).broadcast_url
    if (!broadcastUrl) throw new Error(`No broadcast URL for match ${matchId}`)
    const relay = broadcastUrl.replace(/\/$/, '')
    const sync = await json(`${relay}/sync`)
    if (!Number.isInteger(sync.fragment)) throw new Error('The relay returned no fragment index')

    const directory = resolve(target)
    await mkdir(directory)
    const captureAbort = new AbortController()
    const entityCaptures = entities.map(table => captureEntities(table, broadcastUrl, directory, captureAbort.signal))
    const shotsFile = await open(join(directory, 'shots.ndjson'), 'wx')
    const counts = new Map()
    const manifest = { matchId, sync, fragments: [], startedAtUtc: new Date().toISOString() }
    try {
        await writeFile(join(directory, 'start.bin'), await fragment(`${relay}/${sync.signup_fragment}/start`))
        await writeFile(join(directory, 'full.bin'), await fragment(`${relay}/${sync.fragment}/full`))
        for (let index = sync.fragment; index < sync.fragment + count; index++) {
            const bytes = await fragment(`${relay}/${index}/delta`, true)
            const filename = `delta-${index}.bin`
            await writeFile(join(directory, filename), bytes)
            const shots = []
            const lastTick = readFragment(bytes, (type, tick, readBody) => {
                counts.set(type, (counts.get(type) ?? 0) + 1)
                if (type !== 450) return
                shots.push(JSON.stringify({ tick, ...decodeShot(readBody()) }))
            })
            if (shots.length) await shotsFile.writeFile(shots.join('\n') + '\n')
            manifest.fragments.push({ filename, lastTick, shots: shots.length })
            console.log(`${filename}: last tick ${lastTick}, ${shots.length} shots`)
        }
        // The hosted entity streams can trail the directly fetched fragments.
        await sleep(12_000)
    } catch (error) {
        manifest.error = error.message
    } finally {
        captureAbort.abort()
        await shotsFile.close()
        const stats = await Promise.all(entityCaptures)
        manifest.entities = Object.fromEntries(entities.map((table, i) => [table, stats[i]]))
        manifest.packetCounts = Object.fromEntries(counts)
        await writeFile(join(directory, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n')
    }
    await decodeSavedCombat(directory)
    console.log(JSON.stringify(manifest.entities))
    if (manifest.error) throw new Error(manifest.error)
}

main().catch(error => {
    console.error(error.message)
    process.exitCode = 1
})
