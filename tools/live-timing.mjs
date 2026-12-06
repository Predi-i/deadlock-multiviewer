import { spawn } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const [matchId, ...extra] = process.argv.slice(2)
if (!/^\d+$/.test(matchId ?? '') || extra.length) {
    console.error('Usage: node tools/live-timing.mjs <match-id>')
    process.exitCode = 1
} else {
    const executable = fileURLToPath(new URL('../native/target/release/deadlock-multiviewer.exe', import.meta.url))
    const child = spawn(executable, ['--trace-live', matchId], { windowsHide: true, stdio: 'inherit' })
    process.on('SIGINT', () => child.kill())
    child.on('error', error => console.error(error.message))
    child.on('close', code => { process.exitCode = code ?? 1 })
}
