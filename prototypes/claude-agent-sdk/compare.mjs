import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { chmodSync, copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync,
  readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { runTurn } from './adapter.mjs'
import { fake, fixture, numbered, transcript } from './test/fake-cli.mjs'

const here = fileURLToPath(new URL('.', import.meta.url))
const binary = resolve(here, process.env.PROCESSFILE_BIN || '../../target/debug/processfile')
const repo = resolve(here, '../..')
const temp = mkdtempSync(join(tmpdir(), 'comparison-'))
const fresh = () => mkdtempSync(join(temp, 'case-'))
const read = path => readFileSync(path, 'utf8')
const task = prompt => prompt.match(/^- `(.*\/material\/task\.md)`:/m)[1]
const elapsed = start => Math.round(performance.now() - start)

function script(name, path, n) {
  const resumed = name === 'resume' && n === 2
  const content = read(join(repo, 'examples/greeting/approval.md'))
  const events = transcript(path, resumed ? 'plan-1' : 'plan-' + n, content)
  const [init, limit, use, user, result] = events
  if (name === 'no read') events.splice(2, 2)
  if (name === 'partial') {
    const first = content.split('\n')[0]
    use.message.content[0].input.limit = 1
    user.message.content[0].content = numbered(first)
    Object.assign(user.tool_use_result.file, { content: first, numLines: 1 })
  }
  if (name === 'prose') delete result.structured_output
  if (name === 'overage') limit.rate_limit_info.isUsingOverage = true
  if (resumed) Object.assign(result.modelUsage[init.model], { inputTokens: 105, outputTokens: 70 })
  if (name === 'failure' || (name === 'resume' && !resumed)) {
    const limited = name === 'resume'
    if (limited) limit.rate_limit_info.status = 'rejected'
    events.splice(2, 3,
      { type: 'assistant', session_id: init.session_id, message: {}, error: limited ? 'rate_limit' : 'unknown' },
      { type: 'result', session_id: init.session_id, subtype: 'success', is_error: true,
        result: limited ? 'session limit' : 'unrecognized failure', modelUsage: limited ? result.modelUsage : {} })
    return { events, code: 1 }
  }
  return { events, code: 0 }
}

function project(name) {
  const root = fresh()
  const cwd = join(root, 'project')
  const agents = join(root, 'agents')
  const bin = join(agents, 'bin')
  const env = { PATH: bin + ':/usr/bin:/bin', TMPDIR: tmpdir(), GIT_CONFIG_GLOBAL: '/dev/null',
    GIT_CONFIG_NOSYSTEM: '1', HOME: join(root, 'home'), PROCESSFILE_HOME: join(root, 'state'),
    CLAUDE_CONFIG_DIR: join(root, 'config'), CODEX_HOME: join(root, 'codex') }
  for (const dir of [bin, join(agents, 'calls'), join(agents, 'turns'), env.HOME,
    env.PROCESSFILE_HOME, env.CLAUDE_CONFIG_DIR, env.CODEX_HOME]) mkdirSync(dir, { recursive: true })
  const example = join(repo, 'examples/greeting')
  cpSync(join(example, 'project'), cwd, { recursive: true })
  cpSync(join(repo, 'examples/prompts'), join(cwd, '.processfile'), { recursive: true })
  copyFileSync(join(example, 'real.yaml'), join(cwd, 'Processfile.yaml'))
  copyFileSync(join(example, 'approval.md'), join(root, 'approval.md'))
  function call(cmd, ...args) {
    const result = spawnSync(cmd, args, { cwd, env, encoding: 'utf8', timeout: 60000 })
    if (result.error) throw result.error
    if (cmd !== binary) assert.equal(result.status, 0, result.stderr)
    return result
  }
  const git = (...args) => call('git', ...args).stdout
  git('init', '-b', 'main')
  git('add', '.')
  git('-c', 'user.name=Fixture', '-c', 'user.email=test@example.invalid', 'commit', '-m', 'Greeting')
  for (const tool of ['claude', 'codex']) {
    if (name === 'missing' && tool === 'claude') continue
    copyFileSync(join(repo, 'tests/fakes/agent.sh'), join(bin, tool))
    chmodSync(join(bin, tool), 0o755)
  }
  writeFileSync(join(agents, 'claude.version'), '2.1.358 (Claude Code)\n')
  writeFileSync(join(agents, 'codex.version'), 'codex-cli 0.179.0\n')
  writeFileSync(join(agents, 'claude.login'),
    '{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max"}')
  writeFileSync(join(agents, 'codex.login'), 'Logged in using ChatGPT\n')
  for (let n = 1; n <= 3; n++) {
    const turn = join(agents, 'turns/plan-' + n)
    const { events, code } = script(name, '@TASK@', n)
    writeFileSync(turn + '.template', events.map(e => JSON.stringify(e)).join('\n') + '\n')
    writeFileSync(turn + '.code', String(code))
    writeFileSync(turn + '.sh', [
      "task=$(sed -n 's/^- `\\(.*\\/material\\/task\\.md\\)`:.*/\\1/p' \"$call/prompt\" | head -n 1)",
      '[ -n "$task" ]',
      'turn="$here/turns/${call##*/}"',
      'sed "s|@TASK@|$task|g" "$turn.template" >"$turn.out"',
    ].join('\n'))
  }
  function pf(...args) {
    for (const tool of ['claude', 'codex']) {
      const found = call('sh', '-c', 'command -v ' + tool + ' || true').stdout.trim()
      assert.equal(found, name === 'missing' && tool === 'claude' ? '' : join(bin, tool))
    }
    return call(binary, ...args)
  }
  const snapshot = () => [git('rev-parse', 'HEAD'), git('status', '--porcelain', '--ignored'),
    readdirSync(env.PROCESSFILE_HOME, { recursive: true })]
  return { pf, cwd, agents, snapshot }
}

function tokens(usages) {
  return ['input', 'cached', 'output'].map(key =>
    usages.length && usages.every(u => u[key] != null)
      ? usages.reduce((sum, u) => sum + u[key], 0) : '?').join('/')
}

function cli(name, { pf, agents }) {
  const start = performance.now()
  const first = pf('run', '--input', '../approval.md')
  const runs = JSON.parse(pf('status', '--json').stdout)
  const calls = join(agents, 'calls')
  if (name === 'missing') {
    const ms = elapsed(start)
    assert.notEqual(first.status, 0)
    const refusal = (first.stderr + first.stdout).trim()
    assert.match(refusal, /claude.*does not run/)
    assert.deepEqual(runs, [])
    assert.deepEqual(readdirSync(calls), [])
    return { row: ['no run', 0, tokens([])], ms, pause: `refused (exit ${first.status}): ${refusal}` }
  }
  assert.equal(first.status, 10, first.stdout + first.stderr)
  const [{ run }] = runs
  let last = first
  if (name === 'resume') {
    assert.match(first.stdout + first.stderr, /usage limit/)
    last = pf('resume', run)
    assert.equal(last.status, 10)
    assert.match(read(join(calls, 'plan-2/arguments')), /--resume\nplan-1\n/)
  }
  const ms = elapsed(start)
  const outputs = JSON.parse(pf('inspect', run, '--json').stdout).events.map(e => e.content?.Output)
  const usages = outputs.filter(o => o?.agent?.runtime === 'claude').map(o => o.agent.usage)
  const plans = readdirSync(calls).filter(file => file.startsWith('plan-'))
  assert.ok(plans.length, last.stdout + last.stderr)
  for (const plan of plans) {
    const events = read(join(agents, 'turns', plan + '.out')).trim().split('\n').map(JSON.parse)
    const tool = events.find(e => e.type === 'assistant')?.message.content?.[0]
    if (name !== 'no read' && name !== 'failure' && !(name === 'resume' && plan === 'plan-1'))
      assert.equal(tool.input.file_path, task(read(join(calls, plan, 'prompt'))))
  }
  const text = last.stdout + last.stderr
  const completed = readdirSync(calls).includes('check_plan-1')
  const outcome = completed ? 'completed' : text.includes('no retries left') ? 'exhausted'
    : text.includes('usage limit') ? 'limited' : text.includes('plan: blocked:') ? 'blocked' : text
  const row = [outcome, plans.length, tokens(usages)]
  const [{ state, reason }] = JSON.parse(pf('status', '--json').stdout)
  const pause = `${state}: ${JSON.stringify(String(reason).split('. Its output')[0])}` +
    (completed ? ' (harness artifact: the check_plan turn after the completed plan is unscripted)' : '')
  const prompt = read(join(calls, 'plan-1/prompt'))
  const args = read(join(calls, 'plan-1/arguments')).split('\n')
  assert.ok(args.includes('--json-schema'))
  const schema = JSON.parse(args[args.indexOf('--json-schema') + 1])
  assert.equal(read(task(prompt)).trim(), read(join(repo, 'examples/greeting/approval.md')).trim())
  return { row, ms, pause, baseline: { prompt, schema, inputs: [task(prompt)] } }
}

async function sdk(name, baseline, cwd) {
  const { request, ledger } = fixture(fresh())
  Object.assign(request, baseline)
  if (cwd) request.cwd = cwd
  if (name === 'missing') rmSync(request.executable)
  if (name === 'configuration') request.configDir = request.executable
  if (name === 'late') request.timeoutMs = 10000
  const start = performance.now()
  const statuses = [], reasons = [], sessions = new Map()
  let starts = 0
  for (let n = 1; n <= (name === 'resume' ? 2 : 1); n++) {
    const { events, code } = script(name, request.inputs[0], n)
    const mock = fake(events, { exitCode: code, exitDelayMs: name === 'late' ? 3000 : 50 })
    const result = await runTurn(request, { transport: mock.transport, ledger })
    assert.equal(result.starts, mock.calls.length)
    starts += result.starts
    statuses.push(result.status)
    reasons.push(result.status + (result.reason ? ': ' + result.reason : ''))
    sessions.set(result.sessionId, result.usage)
    request.continues = result.sessionId
    if (n === 2) assert.ok(mock.calls[0].options.args.includes('--resume=plan-1'))
  }
  assert.equal(readdirSync(ledger.directory).length, starts)
  return { row: [statuses.join('+'), starts, tokens([...sessions.values()])], ms: elapsed(start),
    pause: 'not applicable (no engine); returned ' + reasons.join(', ') }
}

const one = '1206/1000/52', two = '1306/1000/72', unknown = '?/?/?'
const cases = [
  ['answer', ['completed', 1, one], ['answered', 1, one]],
  ['no read', ['completed', 1, one], ['unknown', 1, one]],
  ['prose', ['exhausted', 2, '2412/2000/104'], ['incomplete', 1, one]],
  ['resume', ['completed', 2, two], ['usage_limited+answered', 2, two]],
  ['overage', ['limited', 1, one], ['usage_limited', 1, unknown]],
  ['failure', ['blocked', 1, unknown], ['unknown', 1, unknown]],
  ['missing', ['no run', 0, unknown], ['infrastructure', 0, unknown]],
  ['configuration', null, ['infrastructure', 0, unknown]],
  ['partial', ['completed', 1, one], ['unknown', 1, one]],
  ['late', null, ['answered', 1, one]],
]
const kinds = ['required_gate', 'required_escalation', 'routine_action', 'repeated_approval']
// Interventions are actual owner actions (docs/measuring-handoffs.md). The harness scripts
// none, and these functions take no pause or refusal, so neither can become an intervention.
const interventions = {
  cli: () => Object.fromEntries(kinds.map(kind => [kind, 0])),
  sdk: () => Object.fromEntries(kinds.map(kind => [kind, 'unknown'])),
}
const missed = {
  cli: ['required input read verified', 'account launch accounting'],
  sdk: ['subscription login examined', 'isolation boundary'],
}
function unknowns(row) {
  return row ? ['input', 'cached', 'output'].filter((_, i) => row[2].split('/')[i] === '?') : ['not run']
}
try {
  let baseline
  console.log('Rows give outcome, plan starts and input/cached/output tokens. ? is unknown. Times are harness ms, not comparable.')
  console.log('CLI interventions: observed with mocks; the harness performed no owner action. SDK interventions: unknown (no engine).')
  console.log('SDK launch accounting uses a local ledger, only a stand-in for account-wide accounting.')
  for (const [name, expectedCli, expectedSdk] of cases) {
    const current = expectedCli && cli(name, project(name))
    if (current) assert.deepEqual(current.row, expectedCli)
    baseline ??= current.baseline
    if (current?.baseline) assert.deepEqual(current.baseline.schema, baseline.schema)
    const candidate = await sdk(name, baseline)
    assert.deepEqual(candidate.row, expectedSdk)
    const sides = {
      CLI: current ? { row: current.row, ms: current.ms, pause: current.pause,
        interventions: interventions.cli(), missed: current.row[1] ? missed.cli : ['no turn started'], unknowns: unknowns(current.row) }
        : { row: 'unknown (not matched)', unknowns: ['not run'] },
      SDK: { row: candidate.row, ms: candidate.ms, pause: candidate.pause,
        interventions: interventions.sdk(), missed: candidate.row[1] ? missed.sdk : ['no turn started'],
        unknowns: [...unknowns(candidate.row), 'interventions'] },
    }
    if (current) assert.ok(Object.values(sides.CLI.interventions).every(count => count === 0))
    console.log(name, JSON.stringify(sides))
  }
  const rollback = project('answer')
  const before = rollback.snapshot()
  assert.deepEqual((await sdk('failure', baseline, rollback.cwd)).row, ['unknown', 1, unknown])
  assert.deepEqual(rollback.snapshot(), before)
  assert.deepEqual(cli('answer', rollback).row, cases[0][1])
  console.log('CLI rollback passed')
} finally {
  rmSync(temp, { recursive: true, force: true })
}
