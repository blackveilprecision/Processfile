import { EventEmitter } from 'node:events'
import { PassThrough } from 'node:stream'
import { createInterface } from 'node:readline'
import { createHash } from 'node:crypto'
import { copyFileSync, chmodSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const sample = 'alpha\nbeta\n'

export function fixture(root) {
  const dir = name => {
    const path = join(root, name)
    mkdirSync(path)
    return path
  }
  const cwd = dir('work')
  const input = join(cwd, 'task.md')
  writeFileSync(input, sample)
  function executable(name) {
    const path = join(root, name)
    copyFileSync(new URL('../../../tests/fakes/none.sh', import.meta.url), path)
    chmodSync(path, 0o755)
    return path
  }
  const binary = executable('fake')
  const request = {
    requestId: 'one', prompt: 'Read the task', schema: { type: 'object' }, cwd,
    home: dir('home'), configDir: dir('config'), tmpDir: dir('tmp'), executable: binary,
    executableDigest: createHash('sha256').update(readFileSync(binary)).digest('hex'),
    isolationHelper: executable('helper'), inputs: [input], model: 'claude-sonnet-5-6',
    timeoutMs: 3000, maxTurns: 4,
  }
  return { request, ledger: { directory: dir('ledger'), limit: 2 } }
}

const tokens = (inputTokens, outputTokens, cacheReadInputTokens, cacheCreationInputTokens) =>
  ({ inputTokens, outputTokens, cacheReadInputTokens, cacheCreationInputTokens })

// CLI-style numbered display text. The adapter must never use it as evidence.
export const numbered = content =>
  content.split('\n').map((line, i) => String(i + 1).padStart(6) + '\t' + line).join('\n')

// A Read tool_use and its user message with a tool_result and a top-level tool_use_result.
export function read(path, { id = 'read', content = sample, session = 'plan-1', display, structured } = {}) {
  const lines = content.split('\n')
  const file = { filePath: path, content, startLine: 1, numLines: lines.length, totalLines: lines.length }
  return [
    { type: 'assistant', session_id: session, message: { role: 'assistant', content: [
      { type: 'tool_use', name: 'Read', id, input: { file_path: path } },
    ] } },
    { type: 'user', session_id: session, message: { role: 'user', content: [
      { type: 'tool_result', tool_use_id: id, content: display ?? numbered(content) },
    ] }, tool_use_result: structured ?? { type: 'text', file } },
  ]
}

export function transcript(path, session_id = 'plan-1', content = sample) {
  const model = 'claude-sonnet-5-6'
  return [
    { type: 'system', subtype: 'init', model, apiKeySource: 'none', claude_code_version: '2.1.358' },
    { type: 'rate_limit_event', rate_limit_info: { status: 'allowed', resetsAt: 1798300000, isUsingOverage: false } },
    ...read(path, { content, session: session_id }),
    { type: 'result', subtype: 'success', is_error: false, total_cost_usd: 0.0125,
      modelUsage: { [model]: tokens(5, 50, 1000, 200), 'claude-haiku-5-5': tokens(1, 2, 0, 0) },
      structured_output: { content: 'THE PLAN: greet.sh accepts a name.', missing_information: null,
        assumptions: [], flags: [], notes: { feedback: [], judgments: [], research: [] } } },
  ].map(event => ({ ...event, session_id }))
}

// Scenario options: exitDelayMs (the result line first, then exit on a timer; 0 is the
// next tick), exitCode, exitSignal (dies by itself), ignoreTerm (exits only on SIGKILL),
// neverExit (ignores every kill), hang (no automatic exit; a function gets send and end).
export function fake(events, { permissions = [], hang, exitCode = 0, exitSignal = null,
  exitDelayMs = 0, ignoreTerm = false, neverExit = false } = {}) {
  const calls = [], replies = []
  function transport(options) {
    const kills = []
    const child = Object.assign(new EventEmitter(), {
      stdin: new PassThrough(), stdout: new PassThrough(), exitCode: null, signalCode: null,
      killed: false, kill(sig) {
        kills.push(sig)
        child.killed = true
        if (neverExit || (ignoreTerm && sig !== 'SIGKILL')) return true
        setImmediate(end, null, sig)
        return true
      },
    })
    calls.push({ options, child, kills })
    function end(code, signal) {
      if (child.stdout.writableEnded) return
      Object.assign(child, { exitCode: code, signalCode: signal })
      child.emit('exit', code, signal)
      child.stdout.end()
    }
    const send = message => child.stdout.write(JSON.stringify(message) + '\n')
    function play() {
      if (replies.length < permissions.length) {
        send({ type: 'control_request', request_id: String(replies.length),
          request: { subtype: 'can_use_tool', ...permissions[replies.length] } })
        return
      }
      for (const event of events) send(event)
      if (typeof hang === 'function') hang(send, end)
      else if (!hang) setTimeout(end, exitDelayMs, exitSignal ? null : exitCode, exitSignal)
    }
    createInterface({ input: child.stdin }).on('line', line => {
      const message = JSON.parse(line)
      if (message.type === 'control_request')
        send({ type: 'control_response', response: { subtype: 'success', request_id: message.request_id, response: {} } })
      if (message.type === 'user') setImmediate(play)
      if (message.type === 'control_response') {
        replies.push(message.response.response)
        setImmediate(play)
      }
    })
    return child
  }
  return { transport, calls, replies }
}
