import { createInterface } from 'node:readline'
import { Readable } from 'node:stream'

const api = 'https://api.deadlock-api.com'
const query = `SELECT tick, entity_index, delta_type, "m_PlayerDataGlobal__m_nHeroID" AS hero,
    "m_PlayerDataGlobal__m_iHealth" AS hp, "m_PlayerDataGlobal__m_iHealthMax" AS max_hp
    FROM CCitadelPlayerController
    WHERE "m_PlayerDataGlobal__m_iHealth" IS NOT NULL OR delta_type IN ('delete', 'leave')`

async function get(path) {
    const response = await fetch(api + path, { signal: AbortSignal.timeout(12_000) })
    if (!response.ok) throw new Error(`${path}: HTTP ${response.status}`)
    return response.json()
}

async function findPublicBroadcast(urls) {
    const active = await get('/v1/matches/active')
    const fullMatches = new Set(active.filter(match => match.players?.length === 12)
        .map(match => match.match_id))
    const candidates = urls.filter(entry => fullMatches.has(entry.match_id))
        .sort((a, b) => b.updated_at - a.updated_at)

    for (const entry of candidates) {
        try {
            const syncUrl = new URL(entry.broadcast_url.replace(/\/$/, '') + '/sync')
            const response = await fetch(syncUrl, { signal: AbortSignal.timeout(3_000) })
            if (response.ok) {
                if (Number.isInteger((await response.json()).tick)) return entry
            } else {
                await response.body?.cancel()
            }
        } catch {
            // The public list can include matches whose relay has not started yet.
        }
    }
    throw new Error('No active 12-player match with a responding relay. Try again or pass a match ID.')
}

async function main() {
    const [matchId, ...extraArgs] = process.argv.slice(2)
    if (extraArgs.length || (matchId && !/^\d+$/.test(matchId))) {
        throw new Error('Usage: node tools/live-timing.mjs [match_id]')
    }

    const [urls, heroNames] = await Promise.all([
        get('/v1/matches/live/urls'),
        get('/v1/assets/heroes').then(rows => new Map(rows.map(hero => [hero.id, hero.name])))
            .catch(() => new Map()),
    ])
    const stream = matchId ? urls.find(entry => String(entry.match_id) === matchId) : await findPublicBroadcast(urls)
    const params = new URLSearchParams({ query })
    if (stream) params.set('broadcast_url', stream.broadcast_url)
    else params.set('match_id', matchId)

    console.log(`Match ${stream?.match_id ?? matchId} | Deadlock > Watch > Search By Match ID`)
    console.log('UTC arrival times | HP drops of at least 100 and deaths | Ctrl+C to stop')
    const response = await fetch(`${api}/v1/matches/demo/live/query?${params}`, {
        headers: { Accept: 'text/event-stream' },
    })
    if (!response.ok || !response.headers.get('content-type')?.includes('text/event-stream')) {
        throw new Error(`Live query HTTP ${response.status}: ${(await response.text()).slice(0, 300)}`)
    }

    const lines = createInterface({ input: Readable.fromWeb(response.body), crlfDelay: Infinity })
    const heroes = new Map()
    let event = 'message'
    let data = []
    let firstTick = null

    for await (const line of lines) {
        if (line.startsWith('event:')) event = line.slice(6).trim()
        if (line.startsWith('data:')) data.push(line.slice(5).trimStart())
        if (line || !data.length) continue

        const received = new Date().toISOString()
        const row = JSON.parse(data.join('\n'))
        if (event === 'error') throw new Error(`Live query ${row.status}: ${row.error}`)
        if (event === 'end') break
        if (event === 'status') console.log(`${received} ${row.message}`)
        if (event === 'message') {
            if (firstTick === null) {
                firstTick = row.tick
                console.log(`${received} First live row, tick ${firstTick}`)
            }
            const previous = heroes.get(row.entity_index)
            if (row.delta_type === 'delete' || row.delta_type === 'leave') {
                heroes.delete(row.entity_index)
            } else {
                const current = {
                    hero: row.hero ?? previous?.hero,
                    hp: row.hp ?? previous?.hp,
                    maxHp: row.max_hp ?? previous?.maxHp,
                }
                heroes.set(row.entity_index, current)
                const drop = previous?.hp - current.hp
                if (row.tick > firstTick && current.hero && (drop >= 100 || (drop > 0 && current.hp === 0))) {
                    const death = current.hp === 0 ? ' DEATH' : ''
                    const hero = heroNames.get(current.hero) ?? `hero ${current.hero}`
                    console.log(`${received} tick ${row.tick} ${hero} ` +
                        `HP ${previous.hp} -> ${current.hp}/${current.maxHp ?? '?'}${death}`)
                }
            }
        }

        event = 'message'
        data = []
    }

    if (firstTick === null) throw new Error('The live stream ended before sending any player rows.')
    console.log('Live stream ended.')
}

main().catch(error => {
    console.error(error.message)
    process.exitCode = 1
})
