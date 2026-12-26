// Runs the packaged module with Companion's own host library against a real player.
// Needs: npm i @companion-module/host, and the package unpacked beside this file. PLAYER=<program>, and ffmpeg.
import { InstanceWrapper } from '@companion-module/host'
import { spawn, execSync } from 'node:child_process'
import fs from 'node:fs'
import https from 'node:https'
const bin = process.env.PLAYER
const dir = fs.mkdtempSync('/tmp/obt')
// Two stations, each with a one-minute tape that is already in its folder when the player starts
const station = (id, name) => ({ id, name, output: { aes67: { enabled: true, address: `239.69.8.${id}` } } })
fs.writeFileSync(
	dir + '/settings.json',
	JSON.stringify({
		schemaVersion: 2,
		access: { signIn: 'network' },
		network: { adapter: 'lo' },
		stations: [station(1, 'One'), station(2, 'Two')],
	}),
)
for (const s of [1, 2]) {
	fs.mkdirSync(`${dir}/tapes/${s}`, { recursive: true })
	execSync(`ffmpeg -loglevel error -f lavfi -i sine=duration=60 -ac 2 ${dir}/tapes/${s}/000000000000000${s}.wav`)
}
const start = () => spawn(bin, ['--engine'], { env: { ...process.env, OBT_DIR: dir }, stdio: 'ignore' })
const wait = (ms) => new Promise((r) => setTimeout(r, ms))
let bad = 0
const ok = (n, c, i = '') => {
	bad |= !c
	console.log(c ? 'PASS' : 'FAIL', n, i)
}
let p = start()
await wait(2500)
// An admin key first, because the network is not opened without one, and then the module's own
const L = 'http://localhost:8105/api/v1/'
const send = (m, u, j) => fetch(L + u, { method: m, body: JSON.stringify(j), headers: { 'content-type': 'application/json' } })
const mk = async (name, role, stations = []) => (await send('POST', 'keys', { name, role, stations })).json()
await mk('Admin', 'admin')
const { connectionCode: code } = await mk('Companion', 'operator')
const s = await (await fetch(L + 'settings')).json()
Object.assign(s.access, { network: true, adapter: 'lo' })
ok('network on', (await send('PUT', 'settings', s)).ok)
await wait(800)
for (const n of [1, 2]) {
	const t = (await (await fetch(L + `stations/${n}/tapes`)).json()).tapes[0].id
	await send('PUT', `stations/${n}/playlist`, { items: [t, t] })
}
// A pretend Companion. It keeps the variables in `v`, the feedbacks in `fb` and the light beside the connection in `status`.
const m = await import('./jackfield-emergency-tape/main.js')
const v = {},
	fb = {}
let status
const host = new Proxy(
	{
		setStatus: (a, b) => (status = [a, b]),
		setVariableValues: (x) => x.forEach((i) => (v[i.id] = i.value)),
		updateFeedbackValues: (x) => x.forEach((i) => (fb[i.id] = i.value)),
	},
	{ get: (t, k) => t[k] ?? (() => {}) },
)
const w = new InstanceWrapper('x', host, m.default, [], '2.0.4')
const config = { host: '127.0.0.1', port: 8106, station: 2 }
await w.init({ label: 'tape', isFirstInit: false, config, secrets: { code }, lastUpgradeIndex: 0 })
const feed = (feedbackId) => ({ id: feedbackId, controlId: 'g', feedbackId, options: {}, upgradeIndex: null, disabled: false })
await w.updateFeedbacks({ no_contact: feed('no_contact'), playing: feed('playing'), ready: feed('ready') })
// Presses a button
const act = (id, options = {}) =>
	w.executeActionWithSignal(
		{ id: 'a', controlId: 'c', actionId: id, options, upgradeIndex: null, disabled: false },
		undefined,
		new AbortController().signal,
	)
await wait(1500)
ok('connected, encrypted', status[0] === 'ok', status)
ok('waits, ready', v.state === 'READY' && v.ready === 'yes' && fb.ready && !fb.playing && v.name === 'Two', v.state)
await act('start')
await wait(500)
ok('start', v.state_id === 'playing' && fb.playing, v.left)
const one = async () => (await (await fetch(L + 'stations/1/status')).json()).state
ok('the other station was left alone', (await one()) === 'stopped')
await act('next')
await wait(400)
ok('next', v.item === 2)
await act('play', { item: 1, at: 30 })
await wait(500)
ok('play a chosen place', v.item === 1 && v.seconds_left <= 30 && v.seconds_left > 27, v.left)
await act('stop')
await wait(1700)
ok('stop', v.state === 'READY' && !fb.playing)
await act('toggle')
await wait(500)
ok('toggle', v.state_id === 'playing')
// The player crashes and comes back
p.kill('SIGKILL')
await wait(3200)
ok('lost contact is shown', fb.no_contact === true && v.state === 'NO CONTACT')
p = start()
await wait(4000)
ok('reconnects, and the tape is still playing', fb.no_contact === false && v.state_id === 'playing', status)
await wait(32000)
ok('stays connected', fb.no_contact === false)
p.kill('SIGKILL')
await wait(300)
execSync(`openssl req -x509 -newkey rsa:2048 -nodes -keyout ${dir}/k.pem -out ${dir}/c.pem -days 9 -subj /CN=x 2>/dev/null`)
// Something else answers at the player's address, with a certificate of its own
let heard = ''
const fake = https
	.createServer({ key: fs.readFileSync(dir + '/k.pem'), cert: fs.readFileSync(dir + '/c.pem') }, (q, r) => {
		heard += JSON.stringify(q.headers)
		r.end()
	})
	.listen(8106)
fake.on('upgrade', (q, k) => {
	heard += JSON.stringify(q.headers)
	k.destroy()
})
await wait(4000)
await act('start')
await wait(300)
ok('impostor is spotted', /NOT the player/.test(status[1]), status)
ok('impostor never saw the key', heard === '', heard)
fake.closeAllConnections()
fake.close()
await wait(200)
p = start()
await wait(4500)
ok('back with the real one', fb.no_contact === false, status)
await fetch(L + 'keys/2', { method: 'DELETE' })
await wait(4000)
ok('a removed key is explained', /removed/.test(status[1]), status)
await w.destroy()
p.kill()
fs.rmSync(dir, { recursive: true })
process.exit(bad)
