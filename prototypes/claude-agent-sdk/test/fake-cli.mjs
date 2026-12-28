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

export function transcript(path, session_id = 'plan-1', content = sample) {
  const lines = content.split('\n')
  const display = lines.map((line, i) => String(i + 1).padStart(6) + '→' + line).join('\n')
  const file = { filePath: path, content, startLine: 1, numLines: lines.length, totalLines: lines.length }
  const model = 'claude-sonnet-5-6'
  const tokens = (inputTokens, outputTokens, cacheReadInputTokens, cacheCreationInputTokens) =>
    ({ inputTokens, outputTokens, cacheReadInputTokens, cacheCreationInputTokens })
  return [
    { type: 'system', subtype: 'init', model, apiKeySource: 'none', claude_code_version: '2.1.358' },
    { type: 'rate_limit_event', rate_limit_info: { status: 'allowed', resetsAt: 1798300000, isUsingOverage: false } },
    { type: 'assistant', message: { role: 'assistant', content: [
      { type: 'tool_use', name: 'Read', id: 'read', input: { file_path: path } },
    ] } },
    { type: 'user', message: { role: 'user', content: [
      { type: 'tool_result', tool_use_id: 'read', content: display },
    ] }, tool_use_result: { type: 'text', file } },
    { type: 'result', subtype: 'success', is_error: false, total_cost_usd: 0.0125,
      modelUsage: { [model]: tokens(5, 50, 1000, 200), 'claude-haiku-5-5': tokens(1, 2, 0, 0) },
      structured_output: { content: 'THE PLAN: greet.sh accepts a name.', missing_information: null,
        assumptions: [], flags: [], notes: { feedback: [], judgments: [], research: [] } } },
  ].map(event => ({ ...event, session_id }))
}

export function fake(events, { permissions = [], hang, code = 0, signal = null } = {}) {
  const calls = [], replies = []
  function transport(options) {
    const child = Object.assign(new EventEmitter(), {
      stdin: new PassThrough(), stdout: new PassThrough(), exitCode: null, signalCode: null,
      killed: false, kill(sig) {
        child.killed = true
        end(null, sig)
        return true
      },
    })
    calls.push({ options, child })
    function end(exitCode, signalCode) {
      if (child.stdout.writableEnded) return
      Object.assign(child, { exitCode, signalCode })
      child.emit('exit', exitCode, signalCode)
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
      if (hang) hang(send, end)
      else end(signal ? null : code, signal)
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
