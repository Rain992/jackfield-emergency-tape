// The Bitfocus Companion module. One connection in Companion is one station of the player.
//
// `Link` keeps a live connection to one player PC, which sends its status ten times a second. `TapeInstance` is what
// Companion sees: its settings, buttons (actions), colours (feedbacks), words on buttons (variables) and ready-made
// buttons (presets). With a primary and a secondary there are two links, and `current` picks the one in use.
// The player's API is described in docs/API.md.
import crypto from 'node:crypto'
import https from 'node:https'
import tls from 'node:tls'
import WebSocket from 'ws'
import { InstanceBase, InstanceStatus, combineRgb } from '@companion-module/base'

// The same colours as the player's own page: green is playing or ready, red is a problem
const WHITE = combineRgb(255, 255, 255)
const GREY = combineRgb(40, 46, 54)
const GREEN = combineRgb(23, 101, 47)
const RED = combineRgb(198, 40, 40)
const AMBER = combineRgb(138, 90, 0)

// What the player's states are called on a button
const LABEL = { playing: 'PLAYING', stopping: 'STOPPING', stopped: 'STOPPED' }
// Seconds as 3:07 or 1:02:09
const time = (s) => {
	s = Math.max(0, Math.floor(s))
	const z = (n) => String(n).padStart(2, '0')
	const h = Math.floor(s / 3600)
	const m = Math.floor(s / 60) % 60
	return `${h ? `${h}:${z(m)}` : m}:${z(s % 60)}`
}

// Companion runs these on buttons made with an older version, if a new one ever renames something
export const UpgradeScripts = []

/**
 * Connects only to the real player. Its certificate is its own, so no outside company vouches for it.
 * Instead the connection code holds the fingerprint of its key, checked before anything is sent.
 */
class PinnedAgent extends https.Agent {
	constructor(pin) {
		super({ keepAlive: false })
		this.pin = pin
	}
	createConnection(options, done) {
		const socket = tls.connect({ host: options.host, port: options.port, rejectUnauthorized: false, minVersion: 'TLSv1.2', ALPNProtocols: ['http/1.1'] })
		const fail = (e) => done(e)
		socket.once('error', fail)
		socket.setTimeout(5000, () => socket.destroy(new Error('No answer')))
		socket.once('secureConnect', () => {
			const key = socket.getPeerX509Certificate()?.publicKey.export({ type: 'spki', format: 'der' })
			const pin = key && crypto.createHash('sha256').update(key).digest('base64url')
			if (pin !== this.pin) {
				const e = new Error('IMPOSTOR')
				socket.destroy()
				return done(e)
			}
			socket.setTimeout(0)
			socket.off('error', fail)
			done(null, socket)
		})
	}
}

/** One live connection to one player PC. It keeps trying by itself. */
class Link {
	// The newest status, or null when there is no contact. `seen` is when it came, and `why` what is wrong without one.
	status = null
	seen = 0
	why = 'The player is not answering'
	constructor(module, host, port, pin, key, station) {
		Object.assign(this, { module, host, port, pin, key, station, agent: new PinnedAgent(pin) })
		this.connect()
	}
	close() {
		clearInterval(this.watch)
		const ws = this.ws
		this.ws = null
		ws?.close()
	}
	/** Opens the connection, or opens it again. `watch` below does this whenever the player has gone quiet. */
	connect() {
		this.close()
		const had = this.status
		this.status = null
		if (had) this.module.changed()
		let ws
		try {
			ws = new WebSocket(`wss://${this.host}:${this.port}/api/v1/stations/${this.station}/ws`, {
				agent: this.agent,
				headers: { 'x-api-key': this.key },
				handshakeTimeout: 5000,
				maxPayload: 262144,
			})
		} catch {
			this.why = 'That address is not valid'
			return this.module.changed()
		}
		this.ws = ws
		this.seen = Date.now()
		ws.onopen = () => (this.warned = false)
		ws.onmessage = (m) => {
			if (ws !== this.ws) return
			this.seen = Date.now()
			this.status = JSON.parse(m.data)
			this.module.changed()
		}
		let why = 'The player is not answering'
		let refused = false
		// The player answered, but said no
		ws.on('unexpected-response', (req, res) => {
			why = { 401: 'The connection code is wrong or has been removed', 429: 'Too many wrong codes. Wait a few minutes', 404: 'This code has no station with that number', 421: 'Use the address shown on the player' }[res.statusCode] ?? `The player said ${res.statusCode}`
			refused = true
			req.destroy()
			ws.terminate()
		})
		ws.onerror = (e) => {
			if (e.message === 'IMPOSTOR') {
				why = 'This is NOT the player the code belongs to'
				if (!this.warned) this.module.log('error', "Security: something else is answering at the player's address. Nothing was sent to it.")
				this.warned = true
			}
		}
		ws.onclose = () => {
			if (ws !== this.ws) return
			if (this.status) return void (this.seen = Math.min(this.seen, Date.now() - 1500)) // try again soon
			this.why = why
			this.module.changed()
			// A wrong code is tried only twice a minute, so this PC does not get locked out.
			this.seen = Date.now() + (refused ? 28000 : -1500)
		}
		// The player speaks ten times a second, so two quiet seconds means it is gone.
		this.watch = setInterval(() => {
			if (Date.now() - this.seen < 2000) return
			if (this.status) this.module.log('warn', `Lost contact with the player at ${this.host}`)
			this.why = why
			this.connect()
		}, 500)
	}
}

export default class TapeInstance extends InstanceBase {
	// The status that is shown now, and the links: the player in the settings first, and then the other PC of the pair
	status = null
	links = []

	/** Companion calls this when the connection is added or turned on */
	async init(config, _first, secrets) {
		this.setActionDefinitions(this.actions())
		this.setFeedbackDefinitions(this.feedbacks())
		this.setVariableDefinitions({
			name: { name: 'Name of the station' },
			state: { name: 'State in words' },
			state_id: { name: 'State (playing, stopping, stopped)' },
			ready: { name: 'Ready to put on air (yes or no)' },
			tape: { name: 'Name of the tape' },
			artist: { name: 'Artist' },
			title: { name: 'Title of the song' },
			item: { name: 'Place in the playlist' },
			items: { name: 'Tapes in the playlist' },
			position: { name: 'Time into the tape' },
			left: { name: 'Time left of the tape' },
			seconds_left: { name: 'Seconds left of the tape' },
			problem: { name: 'Current problem' },
			in_use: { name: 'Which PC is in use (Primary, Secondary, or empty with only one)' },
			second_pc: { name: 'Primary and secondary: OK, or what is wrong' },
		})
		this.presets()
		await this.configUpdated(config, secrets)
	}

	/** The settings were changed: start again with the new ones. The connection code is "key.fingerprint". */
	async configUpdated(config, secrets) {
		this.config = config
		const [key, pin] = (secrets?.code || '').trim().split('.')
		this.key = key
		this.pin = pin
		for (const l of this.links) l.close()
		this.links = []
		this.shown = undefined
		this.changed()
		if (!config?.host) return this.updateStatus(InstanceStatus.BadConfig, 'Fill in the address')
		if (!key || !pin) return this.updateStatus(InstanceStatus.BadConfig, 'Paste in the connection code')
		this.updateStatus(InstanceStatus.Connecting)
		this.links = [this.link(config.host, config.port || 8106, pin)]
		this.second(config.second)
	}

	/** The connection was removed or turned off */
	async destroy() {
		for (const l of this.links) l.close()
		this.links = []
	}

	/** What a person fills in in Companion */
	getConfigFields() {
		return [
			{ type: 'textinput', id: 'host', label: 'Address of the player PC', width: 8, default: '' },
			{ type: 'number', id: 'port', label: 'Port', width: 4, default: 8106, min: 1, max: 65535 },
			{ type: 'number', id: 'station', label: 'Station number', width: 4, default: 1, min: 1, max: 9999 },
			{ type: 'secret-text', id: 'code', label: 'Connection code (from the player: Settings, Access and security)', width: 12 },
			{ type: 'textinput', id: 'second', label: 'Second player PC (fills itself in when the player has one. Leave it alone)', width: 12, default: '' },
		]
	}

	link(host, port, pin) {
		return new Link(this, host, port, pin, this.key, this.config.station || 1)
	}
	/** Where the other copy is: "address:port fingerprint". Only ever learnt from the real player. */
	second(text) {
		const m = /^([\w.-]+):(\d+) ([\w-]{43})$/.exec(text || '')
		if (!m || (m[1] === this.config.host && Number(m[2]) === (this.config.port || 8106))) return
		this.links[1]?.close()
		this.links[1] = this.link(m[1], Number(m[2]), m[3])
	}
	/** Notes where the secondary is, when the primary says so */
	learn(from) {
		const p = from.status?.pair
		if (from !== this.links[0] || !p?.otherAddress || !p.otherFingerprint) return
		const text = `${p.otherAddress} ${p.otherFingerprint}`
		if (text === this.config.second) return
		this.config = { ...this.config, second: text }
		this.saveConfig(this.config) // so that it is still known if Companion restarts while the first one is off
		this.second(text)
	}
	/** The one to show and to send to: the one that is playing or would play, not the one on standby. */
	get current() {
		const here = this.links.filter((l) => l.status)
		return here.find((l) => !l.status.standby) ?? here[0]
	}

	/** A link has news: a status, or that contact was lost */
	changed() {
		if (this.links[0]) this.learn(this.links[0])
		const s = this.current?.status ?? null
		if (s) {
			if (!this.status) this.updateStatus(InstanceStatus.Ok)
			return this.update(s)
		}
		if (this.links.length) this.updateStatus(InstanceStatus.ConnectionFailure, this.links[0].why)
		if (this.status || this.shown === undefined) this.lost()
	}

	/** No player can be reached. Old information must not stay on the buttons. */
	lost() {
		this.status = null
		this.shown = null
		this.setVariableValues({ state: 'NO CONTACT', state_id: 'unknown', ready: 'no', tape: '', artist: '', title: '', item: 0, items: 0, position: '--', left: '--', seconds_left: 0, problem: 'No contact with the player', in_use: '', second_pc: '' })
		this.checkAllFeedbacks()
	}

	/** Shows a new status. Companion is only told when something on a button would change, not ten times a second. */
	update(s) {
		const before = this.status
		this.status = s
		const looks = (x) => x && [x.state, x.ready, x.problems.length, x.standby, x.pair?.role, x.pair?.problem].join()
		const text = (x) => x && JSON.stringify([looks(x), x.name, x.tape?.name, x.item, x.items, Math.floor(x.position), Math.floor(x.secondsLeft), x.problems])
		if (text(before) !== text(s))
			this.setVariableValues({
				name: s.name,
				state: s.standby ? 'STANDBY' : s.state === 'stopped' && s.ready ? 'READY' : s.state === 'stopped' ? 'NOT READY' : (LABEL[s.state] ?? s.state),
				state_id: s.state,
				ready: s.ready ? 'yes' : 'no',
				tape: s.tape?.name ?? '',
				artist: s.tape?.artist ?? '',
				title: s.tape?.title ?? '',
				item: s.item ?? 0,
				items: s.items,
				position: time(s.position),
				left: time(s.secondsLeft),
				seconds_left: Math.floor(s.secondsLeft),
				problem: s.problems.join(', '),
				in_use: !s.pair || s.standby ? '' : s.pair.role === 'primary' ? 'Primary' : 'Secondary',
				second_pc: !s.pair ? '' : s.pair.problem || 'OK',
			})
		if (looks(before) !== looks(s)) this.checkAllFeedbacks()
	}

	/**
	 * Start and Stop are too important to lose while one player takes over from the other, so they are sent again for a
	 * few seconds until one takes them. The others are not: a late Next would be a surprise. A newer press ends the wait.
	 */
	async press(name, body = '') {
		const mine = (this.pressed = Symbol(name))
		const until = Date.now() + 8000
		for (;;) {
			const problem = await this.send(name, body)
			if (!problem) return
			const again = problem.again && ['start', 'stop'].includes(name) && Date.now() < until && this.pressed === mine
			if (!again) return this.log(problem.again ? 'error' : 'warn', `${name} did not get through: ${problem.text}`)
			await new Promise((r) => setTimeout(r, 400))
			if (this.pressed !== mine) return
		}
	}
	/** Sends it once. Gives back what went wrong, and whether it is worth trying again. */
	async send(name, body) {
		const l = this.current ?? this.links[0]
		if (!l) return { text: 'fill in the address and the connection code first' }
		return new Promise((done) => {
			const req = https.request(
				{
					host: l.host,
					port: l.port,
					path: `/api/v1/stations/${l.station}/actions/${name}`,
					method: 'POST',
					agent: l.agent,
					headers: { 'x-api-key': this.key, 'content-type': 'application/json', 'content-length': Buffer.byteLength(body) },
					timeout: 3000,
				},
				(res) => {
					let t = ''
					res.on('data', (d) => (t = (t + d).slice(0, 2000)))
					res.on('end', () => {
						done(res.statusCode === 200 ? null : { text: t, again: /standby/.test(t) })
					})
				},
			)
			req.on('timeout', () => req.destroy(new Error('no answer')))
			req.on('error', (e) => {
				done({ text: e.message, again: e.message !== 'IMPOSTOR' })
			})
			req.end(body)
		})
	}

	/** What a button can do. The names on the left are saved in people's buttons, so never rename them. */
	actions() {
		const simple = (name, id) => ({ name, options: [], callback: () => this.press(id) })
		return {
			start: simple('Start', 'start'),
			stop: simple('Stop (fades out)', 'stop'),
			toggle: simple('Start or stop', 'toggle'),
			restart: simple('Play from the top', 'restart'),
			next: simple('Next tape', 'next'),
			previous: simple('Previous tape', 'previous'),
			play: {
				name: 'Play a chosen tape',
				options: [
					{ type: 'number', id: 'item', label: 'Place in the playlist', default: 1, min: 1, max: 1000 },
					{ type: 'number', id: 'at', label: 'Start this many seconds in', default: 0, min: 0, max: 1000000 },
				],
				callback: (a) => this.press('play', JSON.stringify({ item: Number(a.options.item), at: Number(a.options.at) })),
			},
		}
	}

	/** When a button changes colour. These names are saved in people's buttons too. */
	feedbacks() {
		const yes = (name, bgcolor, test, options = []) => ({
			type: 'boolean',
			name,
			defaultStyle: { bgcolor, color: WHITE },
			options,
			callback: (f) => !!test(this.status, f.options),
		})
		return {
			playing: yes('Playing', GREEN, (s) => s && s.state === 'playing'),
			stopping: yes('Fading out', AMBER, (s) => s && s.state === 'stopping'),
			ready: yes('Ready to put on air', GREEN, (s) => s && s.ready),
			not_ready: yes('Not ready to put on air', RED, (s) => s && !s.ready),
			problem: yes('There is a problem', RED, (s) => s && s.problems.length > 0),
			on_secondary: yes('The secondary PC is in use', AMBER, (s) => s && !s.standby && s.pair?.role === 'secondary'),
			pair_problem: yes('Something is wrong with the primary or secondary', AMBER, (s) => s && s.pair?.problem),
			no_contact: yes('No contact with the player', RED, (s) => !s),
		}
	}

	/** Ready-made buttons to drag into place. The last feedback that is true wins, so `gone` comes last. */
	presets() {
		const fb = (feedbackId, style) => ({ feedbackId, options: {}, style })
		const gone = fb('no_contact', { bgcolor: RED, color: WHITE, text: 'NO\\nCONTACT', size: '14' })
		const green = { bgcolor: GREEN, color: WHITE }
		const amber = { bgcolor: AMBER, color: WHITE }
		const red = { bgcolor: RED, color: WHITE }
		const btn = (name, text, down, feedbacks = [], size = '18') => ({
			type: 'simple',
			name,
			style: { text, size, color: WHITE, bgcolor: GREY },
			steps: [{ down: down.map((actionId) => ({ actionId, options: {} })), up: [] }],
			feedbacks: [...feedbacks, gone],
		})
		const v = (n) => `$(jackfield-emergency-tape:${n})`
		const presets = {
			start: btn('Start', 'START\\nTAPE', ['start'], [fb('not_ready', red), fb('playing', green)]),
			stop: btn('Stop', 'STOP\\nTAPE', ['stop'], [fb('stopping', amber)]),
			toggle: btn('Start or stop', `${v('state')}\\n${v('left')}`, ['toggle'], [fb('not_ready', red), fb('stopping', amber), fb('playing', green)], '14'),
			restart: btn('From the top', 'FROM\\nTOP', ['restart']),
			next: btn('Next', 'NEXT\\nTAPE', ['next']),
			previous: btn('Previous', 'PREV\\nTAPE', ['previous']),
			status: btn('Tape display', `${v('name')}\\n${v('state')}\\n${v('left')}`, [], [fb('not_ready', red), fb('stopping', amber), fb('playing', green)], '14'),
			pair: btn('Primary and secondary', `IN USE\\n${v('in_use')}`, [], [fb('pair_problem', { ...amber, text: v('second_pc'), size: '7' })], '14'),
			tape: btn('Tape name', v('tape'), [], [fb('problem', { ...red, text: v('problem'), size: '7' })], '7'),
		}
		this.setPresetDefinitions(
			[{ id: 'main', name: 'Tape', definitions: [{ id: 'buttons', type: 'simple', name: 'Buttons', presets: Object.keys(presets) }] }],
			presets,
		)
	}
}
