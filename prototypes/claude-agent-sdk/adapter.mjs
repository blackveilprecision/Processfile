import { query } from '@anthropic-ai/claude-agent-sdk'
import { createHash } from 'node:crypto'
import { accessSync, constants, mkdirSync, mkdtempSync, readFileSync, realpathSync,
  rmdirSync, statSync } from 'node:fs'
import { isAbsolute, join, relative, resolve } from 'node:path'

function usage(result) {
  const models = Object.values(result?.modelUsage ?? {})
  function sum(...fields) {
    const values = models.flatMap(model => fields.map(key => model?.[key]))
    return values.length && values.every(n => Number.isSafeInteger(n) && n >= 0)
      ? values.reduce((a, b) => a + b) : null
  }
  const cost = result?.total_cost_usd
  return {
    input: sum('inputTokens', 'cacheCreationInputTokens', 'cacheReadInputTokens'),
    cached: sum('cacheReadInputTokens'), output: sum('outputTokens'),
    estimated_cost: models.length && Number.isFinite(cost) && cost >= 0 ? Math.round(cost * 1e6) : null,
  }
}

function file(path, mode) {
  if (!isAbsolute(path) || !statSync(path).isFile()) throw Error('expected absolute file')
  accessSync(path, mode)
  return realpathSync(path)
}

// Grace for each step of terminate(): SIGTERM, then SIGKILL.
export const GRACE_MS = 1000
const DEFAULT_TIMEOUT_MS = 600000

// SDKUserMessage.tool_use_result is unknown. The block content is display text.
function completeRead(output, path, bytes) {
  const { type, file, ...extra } = output ?? {}
  if (type !== 'text' || !file || typeof file !== 'object' || Object.keys(extra).length) return false
  const { filePath, content, startLine, numLines, totalLines, truncatedByTokenCap = false,
    ...unknown } = file
  return filePath === path && startLine === 1 && truncatedByTokenCap === false &&
    !Object.keys(unknown).length && typeof content === 'string' && content.isWellFormed() &&
    Number.isSafeInteger(numLines) && numLines > 0 && numLines === totalLines &&
    numLines === content.split('\n').length && bytes.equals(Buffer.from(content, 'utf8'))
}

function samePath(cwd, a, b) {
  try {
    return realpathSync(resolve(cwd, a)) === realpathSync(b)
  } catch {
    return false
  }
}

// Rules a-e of the README. Returns null when the input is verified, otherwise the first failed rule.
function evidence(path, bytes, { cwd, uses, results, denied, session }) {
  const named = uses.filter(({ block }) => block.name === 'Read' &&
    typeof block.input?.file_path === 'string' &&
    (block.input.file_path === path || samePath(cwd, block.input.file_path, path)))
  if (!named.length) return 'a: no Read of this path'
  const failures = named.map(({ block, event }) => {
    const { id, input } = block
    if (typeof id !== 'string' || !id.trim() || uses.filter(u => u.block.id === id).length !== 1)
      return 'a: Read ID not unique'
    if (Object.keys(input).length !== 1) return 'a: restricted Read'
    if (input.file_path !== path) return 'a: other path string'
    const matched = results.filter(r => r.block.tool_use_id === id)
    if (matched.length !== 1) return 'b: no single tool_result'
    const [{ block: result, event: user, count }] = matched
    if (count !== 1) return 'b: ambiguous user message'
    if (result.is_error !== undefined && result.is_error !== false) return 'b: tool error'
    if (typeof result.content !== 'string' || !result.content) return 'b: no tool_result content'
    if (denied.has(id) || event.error || user.error) return 'b: denied or failed'
    if (event.session_id !== session || user.session_id !== session) return 'c: other session'
    if (!completeRead(user.tool_use_result, path, bytes)) return 'd: incomplete structured result'
    return null
  })
  const failed = failures.find(Boolean)
  if (!failed) return null
  return failures.includes(null) ? 'e: conflicting Read, ' + failed : failed
}

// Wraps the child. After the terminal result, kill calls are deferred so that the
// SDK's cleanup timer cannot destroy a child that is about to exit cleanly.
function watch(child) {
  const w = { exit: null, error: null, held: false, sent: [], deferred: [] }
  const settled = Promise.withResolvers(), exited = Promise.withResolvers()
  w.settled = settled.promise
  child.once('exit', (code, signal) => {
    w.exit = { code, signal }
    exited.resolve()
    settled.resolve()
  })
  child.on('error', error => {
    w.error = error
    settled.resolve()
  })
  w.signal = sig => {
    w.sent.push(sig)
    return child.kill(sig)
  }
  w.process = new Proxy(child, {
    get(target, key) {
      if (key === 'kill') return sig => {
        if (!w.held) return w.signal(sig)
        w.deferred.push(sig)
        return false
      }
      const value = Reflect.get(target, key)
      return typeof value === 'function' ? value.bind(target) : value
    },
  })
  // Forwards termination: SIGTERM, then SIGKILL, each followed by GRACE_MS.
  w.terminate = async () => {
    for (const sig of ['SIGTERM', 'SIGKILL']) {
      if (w.exit) return true
      w.signal(sig)
      await Promise.race([exited.promise, new Promise(done => setTimeout(done, GRACE_MS))])
    }
    return Boolean(w.exit)
  }
  return w
}

function takeSlot({ directory, limit }) {
  for (let i = 1; i <= limit; i++) {
    try {
      mkdirSync(join(directory, String(i)))
      return true
    } catch (error) {
      if (error.code !== 'EEXIST') throw error
    }
  }
  return false
}

export async function runTurn(r, { transport, ledger } = {}) {
  const out = {
    requestId: r.requestId, answer: null, sessionId: null, model: null, version: null,
    usage: usage(), inputs: [], denials: [], starts: 0, exit: null, resetsAt: null, blockers: {},
  }
  const finish = (status, reason = null) => ({ ...out, status, reason })
  if (typeof transport !== 'function') {
    out.blockers = { firstPartySubscription: 'unknown', noPaidFallbackOrCredits: 'unknown',
      accountLaunchAccounting: 'unknown', binaryIdentity: 'unknown', nestedIsolation: 'unknown' }
    return finish('refused', 'real turns disabled')
  }
  if (!ledger?.directory || !Number.isSafeInteger(ledger.limit)) return finish('refused', 'no ledger')
  if (r.signal?.aborted) return finish('cancelled')

  // Captured bytes, keyed by the exact path string given in inputs.
  const required = new Map()
  let cwd, resolved
  try {
    file(r.executable, constants.X_OK)
    if (createHash('sha256').update(readFileSync(r.executable)).digest('hex') !== r.executableDigest)
      return finish('infrastructure', 'wrong executable digest')
    file(r.isolationHelper, constants.X_OK)
    cwd = realpathSync(r.cwd)
    for (const dir of [r.configDir, r.tmpDir, ledger.directory])
      rmdirSync(mkdtempSync(join(dir, '.probe-')))
    if (!r.inputs?.length) return finish('infrastructure', 'no required inputs')
    resolved = r.inputs.map(path => file(path, constants.R_OK))
    out.inputs = r.inputs.map(path => ({ path, read: false, reason: 'not evaluated' }))
    for (const path of r.inputs) required.set(path, readFileSync(path))
    if (!takeSlot(ledger)) return finish('refused', 'allowance exhausted')
  } catch (error) {
    return finish('infrastructure', error.message)
  }

  const denied = new Set()
  function permitted(name, input) {
    if (name !== 'Read' || typeof input?.file_path !== 'string') return false
    try {
      const path = realpathSync(resolve(cwd, input.file_path))
      const rel = relative(cwd, path)
      return (!rel.startsWith('../') && rel !== '..') || resolved.includes(path)
    } catch {
      return false
    }
  }
  async function canUseTool(name, input, { toolUseID }) {
    if (permitted(name, input)) return { behavior: 'allow', updatedInput: input }
    denied.add(toolUseID)
    out.denials.push({ name, toolUseID })
    return { behavior: 'deny', message: 'outside read policy' }
  }

  const abortController = new AbortController()
  const halted = Promise.withResolvers(), terminal = Promise.withResolvers()
  let stopped, w, failure, result, rejected = false, mismatch = false
  const uses = [], results = []
  function stop(status) {
    if (stopped) return
    stopped = status
    halted.resolve()
    abortController.abort()
  }
  const cancel = () => stop('cancelled')
  r.signal?.addEventListener('abort', cancel)
  const timer = setTimeout(() => stop('incomplete'), r.timeoutMs ?? DEFAULT_TIMEOUT_MS)
  // The stream is consumed alongside the deadline and cancellation, because after an abort
  // the SDK's iterator only ends once the child's output does, and its return() after the
  // terminal result waits for the child.
  async function consume() {
    const stream = query({ prompt: r.prompt, options: {
      pathToClaudeCodeExecutable: r.executable,
      spawnClaudeCodeProcess(options) {
        out.starts++
        w = watch(transport(options))
        return w.process
      },
      env: { PATH: '/usr/bin:/bin', HOME: r.home, CLAUDE_CONFIG_DIR: r.configDir,
        TMPDIR: r.tmpDir, CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1' },
      cwd, model: r.model, resume: r.continues, maxTurns: r.maxTurns, abortController,
      outputFormat: { type: 'json_schema', schema: r.schema },
      tools: ['Read'], permissionMode: 'default', settingSources: [], mcpServers: {},
      strictMcpConfig: true, canUseTool,
    } })
    for await (const event of stream) {
      if (stopped) return
      if (event.type === 'system' && event.subtype === 'init') {
        out.sessionId ??= event.session_id
        out.model = event.model
        out.version = event.claude_code_version
        if (event.apiKeySource !== 'none') stop('refused')
      }
      if (event.session_id && out.sessionId && event.session_id !== out.sessionId) mismatch = true
      if (event.type === 'rate_limit_event') {
        const limit = event.rate_limit_info
        rejected = limit.status === 'rejected'
        const paid = limit.isUsingOverage || limit.overageInUse || limit.errorCode === 'credits_required'
        out.resetsAt = rejected || paid ? limit.resetsAt ?? null : null
        if (paid) stop('usage_limited')
      }
      if (event.type === 'assistant') {
        if (event.error === 'rate_limit') rejected = true
        for (const block of event.message?.content ?? [])
          if (block.type === 'tool_use') uses.push({ block, event })
      }
      if (event.type === 'user' && Array.isArray(event.message?.content)) {
        const blocks = event.message.content.filter(block => block.type === 'tool_result')
        for (const block of blocks) results.push({ block, event, count: blocks.length })
      }
      if (event.type === 'result') {
        // The terminal result is held until the child's own exit. Later messages are ignored.
        result = event
        out.usage = usage(event)
        if (w) w.held = true
        terminal.resolve()
        break
      }
      if (stopped) return
    }
  }
  await Promise.race([consume().catch(error => { failure ??= error }), halted.promise, terminal.promise])
  // Leaving the iterator starts the SDK's cleanup. The deadline and cancellation stay active
  // until the child's own exit.
  if (w && !stopped) await Promise.race([w.settled, halted.promise])
  let confirmed = Boolean(w?.exit)
  if (w && stopped && !w.exit) {
    w.held = true
    confirmed = await w.terminate()
  }
  clearTimeout(timer)
  r.signal?.removeEventListener('abort', cancel)
  failure ??= w?.error
  if (w) out.exit = { code: w.exit?.code ?? null, signal: w.exit?.signal ?? null, confirmed,
    sent: w.sent, deferred: w.deferred }

  if (w && !confirmed && (stopped || !failure)) return finish('unknown', 'termination unresolved')
  const clean = w?.exit?.code === 0 && w.exit.signal == null && !w.sent.length
  const good = clean && result?.is_error === false && result.subtype === 'success'
  if (stopped && stopped !== 'incomplete') return finish(stopped)
  if (rejected && !good) return finish('usage_limited')
  if (stopped) return finish(stopped, 'timeout')
  const reason = result?.errors?.[0] ?? result?.result ?? failure?.message
  if (['ENOENT', 'EACCES'].includes(failure?.code)) return finish('infrastructure', reason)
  if (result?.subtype === 'error_max_structured_output_retries' || (good && result.structured_output == null))
    return finish('incomplete', 'missing structured output')
  if (!good && r.continues && typeof reason === 'string' && reason.includes('No conversation found with session ID'))
    return finish('incomplete', reason)
  if (!good || mismatch || !out.sessionId || result.session_id !== out.sessionId ||
      (r.continues && r.continues !== out.sessionId)) return finish('unknown', reason ?? 'unclean exit')
  const context = { cwd, uses, results, denied, session: out.sessionId }
  for (const input of out.inputs) {
    input.reason = evidence(input.path, required.get(input.path), context)
    input.read = input.reason === null
  }
  if (out.inputs.some(i => !i.read)) return finish('unknown', 'missing read evidence')
  out.answer = result.structured_output
  return finish('answered')
}
