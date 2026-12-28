import test from 'node:test'
import assert from 'node:assert/strict'
import { chmodSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync,
  writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { runTurn } from '../adapter.mjs'
import { fake, fixture, numbered, read, transcript } from './fake-cli.mjs'

function setup(t) {
  const root = mkdtempSync(join(tmpdir(), 'turn-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const { request, ledger } = fixture(root)
  const events = transcript(request.inputs[0])
  const run = (cli = fake(events)) => runTurn(request, { transport: cli.transport, ledger })
  return { request, ledger, events, run }
}

test('selected executable, structured answer and usage', async t => {
  const { request, events, run } = setup(t)
  const cli = fake(events)
  const result = await run(cli)
  assert.equal(result.status, 'answered', JSON.stringify(result))
  assert.deepEqual(result.answer, events.at(-1).structured_output)
  assert.equal(result.sessionId, 'plan-1')
  assert.equal(result.model, request.model)
  assert.equal(result.version, '2.1.358')
  assert.deepEqual(result.usage, { input: 1206, cached: 1000, output: 52, estimated_cost: 12500 })
  assert.equal(cli.calls.length, 1)
  assert.equal(cli.calls[0].options.command, request.executable)
  assert.equal(events[3].message.content[0].content, '     1\talpha\n     2\tbeta\n     3\t')
  assert.deepEqual(result.inputs, [{ path: request.inputs[0], read: true, reason: null }])
  assert.deepEqual(result.exit, { code: 0, signal: null, confirmed: true, sent: [], deferred: [] })
})

test('no transport, no real turn', async t => {
  const { request, ledger } = setup(t)
  const result = await runTurn(request, { ledger })
  assert.equal(result.status, 'refused')
  assert.deepEqual(Object.values(result.blockers), Array(5).fill('unknown'))
  assert.deepEqual(readdirSync(ledger.directory), [])
})

test('clean environment, no fallback', async t => {
  const keys = ['ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'CLAUDE_CODE_OAUTH_TOKEN', 'CLAUDE_CODE_USE_BEDROCK']
  for (const key of keys) process.env[key] = 'dummy'
  t.after(() => { for (const key of keys) delete process.env[key] })
  const { events, run, request } = setup(t)
  const cli = fake(events)
  await run(cli)
  const { env, args } = cli.calls[0].options
  for (const key of keys) assert.equal(env[key], undefined)
  assert.equal(env.HOME, request.home)
  assert.equal(env.CLAUDE_CONFIG_DIR, request.configDir)
  assert.ok(!args.some(arg => arg.includes('fallback')))
  for (const arg of ['--tools=Read', '--max-turns=4', '--permission-mode=default',
    '--strict-mcp-config', '--setting-sources=']) assert.ok(args.includes(arg))
})

test('only permitted reads, following symlinks', async t => {
  const { events, run, request } = setup(t)
  const link = join(request.cwd, 'link')
  symlinkSync(request.executable, link)
  const permissions = [request.executable, link, request.inputs[0], request.inputs[0]].map((file_path, i) => ({
    tool_name: i === 2 ? 'Bash' : 'Read', input: { file_path }, tool_use_id: i === 3 ? 'read' : String(i),
  }))
  const cli = fake(events, { permissions })
  const result = await run(cli)
  assert.deepEqual(cli.replies.map(r => r.behavior), ['deny', 'deny', 'deny', 'allow'])
  assert.equal(result.denials.length, 3)
  assert.equal(result.status, 'answered')
})

for (const [name, change, status] of [
  ['no read', e => e.splice(2, 2), 'unknown'],
  ['failed read', e => e[3].message.content[0].is_error = true, 'unknown'],
  ['unmatched read', e => e[3].message.content[0].tool_use_id = 'other', 'unknown'],
  ['other file', (e, r) => e[2].message.content[0].input.file_path = r.cwd, 'unknown'],
  ['paid source', e => e[0].apiKeySource = 'user', 'refused'],
  ['overage', e => e[1].rate_limit_info.isUsingOverage = true, 'usage_limited'],
  ['missing structured output', e => delete e[4].structured_output, 'incomplete'],
  ['structured retries', e => e[4].subtype = 'error_max_structured_output_retries', 'incomplete'],
  ['wrong session', e => e[4].session_id = 'different', 'unknown'],
  ['wrong continuation', (_, r) => r.continues = 'different', 'unknown'],
  ['no result', e => e.pop(), 'unknown'],
  ['unrecognized failure', e => e[4].is_error = true, 'unknown'],
]) test(name, async t => {
  const { events, request, run } = setup(t)
  change(events, request)
  const result = await run()
  assert.equal(result.status, status)
  assert.equal(result.answer, null)
  if (name === 'overage' || name === 'paid source') assert.equal(result.usage.input, null)
})

test('a denied ID cannot provide evidence', async t => {
  const { events, run, request } = setup(t)
  const cli = fake(events, { permissions: [
    { tool_name: 'Read', input: { file_path: request.executable }, tool_use_id: 'read' },
  ] })
  assert.equal((await run(cli)).status, 'unknown')
})

test('missing values stay unknown', async t => {
  const { events, run } = setup(t)
  delete events[4].modelUsage['claude-haiku-5-5'].inputTokens
  assert.deepEqual((await run()).usage, { input: null, cached: 1000, output: 52, estimated_cost: 12500 })
})

test('rejection and reset, unless successful', async t => {
  const { events, run } = setup(t)
  events[1].rate_limit_info.status = 'rejected'
  const result = await run(fake(events.slice(0, 2)))
  assert.equal(result.status, 'usage_limited')
  assert.equal(result.resetsAt, 1798300000)
  assert.equal((await run()).status, 'answered')
})

test('timeout ends a hanging turn', async t => {
  const { events, request, run } = setup(t)
  request.timeoutMs = 80
  const cli = fake(events.slice(0, 1), { hang() {} })
  assert.equal((await run(cli)).status, 'incomplete')
  assert.ok(cli.calls[0].child.killed)
})

test('cancel, discard late answer, restart and exhaust slots', async t => {
  const { events, request, run, ledger } = setup(t)
  const controller = new AbortController()
  request.signal = controller.signal
  const cli = fake(events.slice(0, 4), { hang(send) {
    setImmediate(() => {
      controller.abort()
      send(events[4])
    })
  } })
  const result = await run(cli)
  assert.equal(result.status, 'cancelled')
  assert.equal(result.sessionId, 'plan-1')
  assert.equal(result.answer, null)
  assert.ok(cli.calls[0].child.killed)
  delete request.signal
  request.continues = result.sessionId
  const resumed = fake(events)
  assert.equal((await run(resumed)).status, 'answered')
  assert.ok(resumed.calls[0].options.args.includes('--resume=plan-1'))
  assert.deepEqual(readdirSync(ledger.directory).sort(), ['1', '2'])
  assert.equal((await run(resumed)).status, 'refused')
  assert.equal(resumed.calls.length, 1)
})

test('lost session only counts for a continuation', async t => {
  const { events, request, run } = setup(t)
  Object.assign(events[4], { is_error: true, result: 'No conversation found with session ID plan-1' })
  assert.equal((await run()).status, 'unknown')
  request.continues = 'plan-1'
  assert.equal((await run()).status, 'incomplete')
})

test('failure exits invalidate a result', async t => {
  const { events, run } = setup(t)
  for (const end of [{ exitSignal: 'SIGKILL' }, { exitCode: 1 }])
    assert.equal((await run(fake(events, end))).status, 'unknown')
})

test('missing ledger refuses before launch', async t => {
  const { events, request } = setup(t)
  const cli = fake(events)
  assert.equal((await runTurn(request, cli)).status, 'refused')
  assert.equal(cli.calls.length, 0)
})

for (const field of ['executable', 'isolationHelper', 'configDir', 'tmpDir', 'inputs', 'executableDigest'])
  test('preflight ' + field, async t => {
    const { events, request, ledger, run } = setup(t)
    if (field === 'inputs') rmSync(request.inputs[0])
    else if (field.endsWith('Dir')) request[field] = request.executable
    else request[field] += '.missing'
    const cli = fake(events)
    const result = await run(cli)
    assert.equal(result.status, 'infrastructure')
    assert.equal(result.answer, null)
    assert.equal(result.starts, 0)
    assert.deepEqual(readdirSync(ledger.directory), [])
    assert.equal(cli.calls.length, 0)
  })

test('failed spawn still consumes the slot', async t => {
  const { run, ledger } = setup(t)
  const result = await run({ transport() { throw Object.assign(Error('spawn'), { code: 'ENOENT' }) } })
  assert.equal(result.status, 'infrastructure', JSON.stringify(result))
  assert.equal(result.answer, null)
  assert.deepEqual(readdirSync(ledger.directory), ['1'])
})

test('repeated objections stay with their request', async t => {
  const { events, request, run } = setup(t)
  const objections = { objections: ['required evidence missing'] }
  events[4].structured_output = objections
  for (const requestId of ['first', 'second']) {
    request.requestId = requestId
    const result = await run()
    assert.equal(result.requestId, requestId)
    assert.deepEqual(result.answer, objections)
    assert.equal(result.starts, 1)
  }
})

test('adapter cannot directly spawn and no platform CLI was installed', () => {
  const at = path => new URL('../' + path, import.meta.url)
  assert.doesNotMatch(readFileSync(at('adapter.mjs'), 'utf8'), /child_process/)
  assert.ok(!existsSync(at('node_modules/.bin/claude')))
  assert.ok(!readdirSync(at('node_modules/@anthropic-ai')).some(name => name.startsWith('claude-agent-sdk-')))
})

for (const info of [{ overageInUse: true }, { errorCode: 'credits_required' }])
  test('stop immediately on ' + Object.keys(info)[0], async t => {
    const { events, run } = setup(t)
    Object.assign(events[1].rate_limit_info, info)
    const cli = fake(events.slice(0, 2), { hang() {} })
    const result = await run(cli)
    assert.equal(result.status, 'usage_limited')
    assert.equal(result.answer, null)
    assert.ok(cli.calls[0].child.killed)
  })

test('an empty input list cannot bypass evidence', async t => {
  const { request, run } = setup(t)
  request.inputs = []
  const result = await run()
  assert.equal(result.status, 'infrastructure')
  assert.equal(result.starts, 0)
  assert.equal(result.answer, null)
})

test('each required file needs its own successful read', async t => {
  const { request, run, events } = setup(t)
  request.inputs.push(request.isolationHelper)
  assert.equal((await run()).status, 'unknown')
  events[2].message.content.push({ type: 'tool_use', id: 'second', name: 'Read',
    input: { file_path: request.isolationHelper } })
  const second = transcript(request.isolationHelper, 'plan-1', readFileSync(request.isolationHelper, 'utf8'))[3]
  second.message.content[0].tool_use_id = 'second'
  events.splice(4, 0, second)
  assert.equal((await run()).status, 'answered')
})

test('a partial Read cannot certify a multiline input', async t => {
  const { request, events, run } = setup(t)
  const full = events[3]
  assert.equal(full.message.content[0].content, '     1\talpha\n     2\tbeta\n     3\t')
  assert.deepEqual(full.tool_use_result.file, { filePath: request.inputs[0],
    content: 'alpha\nbeta\n', startLine: 1, numLines: 3, totalLines: 3 })
  events[2].message.content[0].input.limit = 1
  events[3] = transcript(request.inputs[0], 'plan-1', 'alpha')[3]
  events[3].tool_use_result.file.totalLines = 3
  const partial = await run()
  assert.equal(partial.status, 'unknown')
  assert.equal(partial.inputs[0].read, false)
  assert.equal(partial.answer, null)
  delete events[2].message.content[0].input.limit
  events[3] = full
  assert.equal((await run()).status, 'answered')
})

test('Read evidence preserves UTF-8 bytes and line endings', async t => {
  const { request, run } = setup(t)
  const path = request.inputs[0]
  writeFileSync(path, 'café\r\n')
  const read = text => run(fake(transcript(path, 'plan-1', text)))
  assert.equal((await read('café\n')).status, 'unknown')
  assert.equal((await read('café\r\n')).status, 'answered')
})

for (const [name, change] of [
  ['past EOF', (e, f, use) => {
    use.input.offset = 100000
    e[3].message.content[0].content = 'File shorter than offset'
  }],
  ['range with apparent full content', (e, f, use) => use.input.limit = 1],
  ['page range', (e, f, use) => use.input.pages = '1'],
  ['numbered display alone', e => delete e[3].tool_use_result],
  ['raw display alone', (e, f) => {
    e[3].message.content[0].content = f.content
    delete e[3].tool_use_result
  }],
  ['malformed output', e => e[3].tool_use_result = null],
  ['non-text output', e => e[3].tool_use_result.type = 'image'],
  ['missing file', e => delete e[3].tool_use_result.file],
  ['wrong path', (e, f) => f.filePath += '.other'],
  ['wrong Read path', (e, f, use) => use.input.file_path = './task.md'],
  ['wrong session', e => e[3].session_id = 'other'],
  ['missing session', e => delete e[2].session_id],
  ['missing result session', e => delete e[3].session_id],
  ['wrong id', e => e[3].message.content[0].tool_use_id = 'other'],
  ['reused id', e => e.splice(4, 0, e[2])],
  ['duplicate result', e => e.splice(4, 0, e[3])],
  ['conflicting error', e => {
    const error = structuredClone(e[3])
    error.message.content[0].is_error = true
    e.splice(4, 0, error)
  }],
  ['ambiguous result', e => e[3].message.content.push({ type: 'tool_result', tool_use_id: 'other' })],
  ['malformed success', e => e[3].message.content[0].is_error = 0],
  ['missing display', e => delete e[3].message.content[0].content],
  ['missing content', (e, f) => delete f.content],
  ['non-string content', (e, f) => f.content = [f.content]],
  ['wrong content', (e, f) => f.content = 'alpha\nBeta\n'],
  ['default truncation', (e, f) => Object.assign(f, { content: 'alpha', numLines: 1, totalLines: 1 })],
  ['token cap', (e, f) => f.truncatedByTokenCap = true],
  ['non-text flag', (e, f) => f.notText = 'not_utf8'],
  ['conflicting output', e => e[3].tool_use_result.error = 'denied'],
  ['wrong start', (e, f) => f.startLine = 2],
  ['wrong total', (e, f) => f.totalLines = 4],
  ['string count', (e, f) => f.numLines = '3'],
  ['zero counts', (e, f) => f.numLines = f.totalLines = 0],
  ['trailing empty line omitted', (e, f) => f.numLines = f.totalLines = 2],
]) test('insufficient Read evidence: ' + name, async t => {
  const { events, run } = setup(t)
  change(events, events[3].tool_use_result.file, events[2].message.content[0])
  const result = await run()
  assert.equal(result.status, 'unknown')
  assert.equal(result.inputs[0].read, false)
  assert.equal(result.answer, null)
})

test('clean exit beyond SDK cleanup grace but within the turn deadline', async t => {
  const { request, events, run } = setup(t)
  request.timeoutMs = 5000
  const cli = fake(events, { exitDelayMs: 3000 })
  const result = await run(cli)
  assert.equal(result.status, 'answered', JSON.stringify(result))
  assert.deepEqual(result.answer, events[4].structured_output)
  assert.equal(cli.calls[0].child.killed, false)
  assert.deepEqual(cli.calls[0].kills, [])
  // The SDK asked to kill the child about two seconds after leaving its iterator.
  assert.deepEqual(result.exit, { code: 0, signal: null, confirmed: true, sent: [], deferred: ['SIGTERM'] })
})

for (const [name, options, status, kills, reason] of [
  ['deadline before exit', { exitDelayMs: 2000 }, 'incomplete', ['SIGTERM'], 'timeout'],
  ['cancel before exit', { exitDelayMs: 2000 }, 'cancelled', ['SIGTERM'], null],
  ['nonzero exit', { exitDelayMs: 20, exitCode: 1 }, 'unknown', [], 'unclean exit'],
  ['own signal', { exitDelayMs: 20, exitSignal: 'SIGSEGV' }, 'unknown', [], 'unclean exit'],
  ['ignored SIGTERM', { ignoreTerm: true, hang: true }, 'incomplete', ['SIGTERM', 'SIGKILL'], 'timeout'],
  ['never exits', { neverExit: true, hang: true }, 'unknown', ['SIGTERM', 'SIGKILL'], 'termination unresolved'],
]) test('after result: ' + name, async t => {
  const { request, events, run } = setup(t)
  const controller = new AbortController()
  request.signal = controller.signal
  request.timeoutMs = name.startsWith('cancel') ? 5000 : 300
  if (name.startsWith('cancel')) setTimeout(() => controller.abort(), 300)
  const cli = fake(events, options)
  const result = await run(cli)
  assert.equal(result.status, status, JSON.stringify(result))
  assert.equal(result.reason, reason)
  assert.equal(result.answer, null)
  assert.equal(result.usage.output, 52)
  assert.deepEqual(cli.calls[0].kills, kills)
  assert.equal(result.exit.confirmed, name !== 'never exits')
})

test('terminate is unresolved also before a result', async t => {
  const { request, events, run } = setup(t)
  request.timeoutMs = 100
  const result = await run(fake(events.slice(0, 2), { neverExit: true, hang: true }))
  assert.equal(result.status, 'unknown')
  assert.equal(result.reason, 'termination unresolved')
  assert.equal(result.exit.confirmed, false)
})

function rejected(name, change) {
  test('insufficient Read evidence: ' + name, async t => {
    const { events, request, run } = setup(t)
    await change(events, request)
    const result = await run()
    assert.equal(result.status, 'unknown', JSON.stringify(result))
    assert.equal(result.inputs[0].read, false)
    assert.match(result.inputs[0].reason, /^[a-e]: /)
    assert.equal(result.answer, null)
  })
}

rejected('CRLF instead of LF', (e, r) => {
  e.splice(2, 2, ...read(r.inputs[0], { content: 'alpha\r\nbeta\r\n' }))
})
rejected('content one byte off', (e, r) => e.splice(2, 2, ...read(r.inputs[0], { content: 'alpha\nbeta' })))
rejected('stripped display without structured result', e => {
  e[3].message.content[0].content = numbered('alpha\nbeta\n').replace(/^ *\d+\t/gm, '')
  delete e[3].tool_use_result
})
rejected('resolved alias of a symlinked input', (e, r) => {
  const link = join(dirname(r.cwd), 'link')
  symlinkSync(r.cwd, link)
  r.inputs = [join(link, 'task.md')]
  e.splice(2, 2, ...read(join(r.cwd, 'task.md')))
})
rejected('null offset', e => e[2].message.content[0].input.offset = null)
rejected('partial read besides a full one', (e, r) => {
  const partial = read(r.inputs[0], { id: 'partial', content: 'alpha' })
  partial[0].message.content[0].input.limit = 1
  partial[1].tool_use_result.file.totalLines = 3
  e.splice(4, 0, ...partial)
})
rejected('failed read besides a full one', (e, r) => {
  const failed = read(r.inputs[0], { id: 'failed' })
  failed[1].message.content[0].is_error = true
  e.splice(2, 0, ...failed)
})
rejected('two full reads with different content', (e, r) => {
  e.splice(4, 0, ...read(r.inputs[0], { id: 'second', content: 'alpha\ngamma\n' }))
})
rejected('reused ID: use, result, use, result', (e, r) => e.splice(4, 0, ...read(r.inputs[0])))
rejected('reused ID: use, use, result', e => e.splice(3, 0, e[2]))

test('an input named through a symlinked directory is matched as given', async t => {
  const { request, ledger } = setup(t)
  const link = join(dirname(request.cwd), 'link')
  symlinkSync(request.cwd, link)
  request.inputs = [join(link, 'task.md')]
  const result = await runTurn(request, { transport: fake(transcript(request.inputs[0])).transport, ledger })
  assert.equal(result.status, 'answered', JSON.stringify(result))
  assert.deepEqual(result.inputs, [{ path: join(link, 'task.md'), read: true, reason: null }])
})

test('a full read after the terminal result does not count', async t => {
  const { events, run } = setup(t)
  const late = events.splice(2, 2)
  events.push(...late)
  const result = await run()
  assert.equal(result.status, 'unknown')
  assert.equal(result.inputs[0].reason, 'a: no Read of this path')
})

test('an unreadable input is an infrastructure failure', async t => {
  const { request, ledger, run } = setup(t)
  if (process.getuid?.() === 0) return t.skip('root can read any file')
  chmodSync(request.inputs[0], 0)
  const cli = fake([])
  const result = await run(cli)
  assert.equal(result.status, 'infrastructure')
  assert.equal(cli.calls.length, 0)
  assert.deepEqual(readdirSync(ledger.directory), [])
})
