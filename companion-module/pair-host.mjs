// Runs the packaged module in Companion's own host library for tests/pair_companion_test.py, which works it through
// standard input ("act start") and reads what it shows from standard output.
import { InstanceWrapper } from '@companion-module/host'
import readline from 'node:readline'
const m = await import('./jackfield-emergency-tape/main.js')
// What the module shows: variables, feedbacks, the light beside the connection, and its settings
const v = {},
	fb = {}
let status,
	config = JSON.parse(process.env.CONFIG)
const host = new Proxy(
	{
		setStatus: (a, b) => (status = [a, b]),
		setVariableValues: (x) => x.forEach((i) => (v[i.id] = i.value)),
		updateFeedbackValues: (x) => x.forEach((i) => (fb[i.id] = i.value)),
		saveConfig: (c) => (config = c),
	},
	{ get: (t, k) => t[k] ?? (() => {}) },
)
const w = new InstanceWrapper('x', host, m.default, [], '2.0.4')
await w.init({ label: 'tape', isFirstInit: false, config, secrets: { code: process.env.CODE }, lastUpgradeIndex: 0 })
const feed = (feedbackId) => ({ id: feedbackId, controlId: 'g', feedbackId, options: {}, upgradeIndex: null, disabled: false })
await w.updateFeedbacks(Object.fromEntries(['no_contact', 'playing', 'ready', 'on_secondary', 'pair_problem'].map((f) => [f, feed(f)])))
// Ten times a second, everything as one line. Lines that come in are buttons to press.
setInterval(() => console.log(JSON.stringify({ v, fb, status, config })), 100)
readline
	.createInterface({ input: process.stdin })
	.on('line', (l) =>
		w.executeActionWithSignal(
			{ id: 'a', controlId: 'c', actionId: l.slice(4), options: {}, upgradeIndex: null, disabled: false },
			undefined,
			new AbortController().signal,
		),
	)
	.on('close', () => process.exit(0))
