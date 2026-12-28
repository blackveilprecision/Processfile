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

// SDKUserMessage.tool_use_result is unknown. The block content is display text.
function completeRead(output, path, bytes) {
  const { type, file, ...extra } = output ?? {}
  if (type !== 'text' || !file || Object.keys(extra).length) return false
  const { filePath, content, startLine, numLines, totalLines, truncatedByTokenCap = false,
    ...unknown } = file
  return filePath === path && startLine === 1 && truncatedByTokenCap === false &&
    !Object.keys(unknown).length && typeof content === 'string' && content.isWellFormed() &&
    numLines > 0 && numLines === totalLines && numLines === content.split('\n').length &&
    bytes.equals(Buffer.from(content, 'utf8'))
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
    usage: usage(), inputs: [], denials: [], starts: 0, resetsAt: null, blockers: {},
  }
  const finish = (status, reason = null) => ({ ...out, status, reason })
  if (typeof transport !== 'function') {
    out.blockers = { firstPartySubscription: 'unknown', noPaidFallbackOrCredits: 'unknown',
      accountLaunchAccounting: 'unknown', binaryIdentity: 'unknown', nestedIsolation: 'unknown' }
    return finish('refused', 'real turns disabled')
  }
  if (!ledger?.directory || !Number.isSafeInteger(ledger.limit)) return finish('refused', 'no ledger')
  if (r.signal?.aborted) return finish('cancelled')

  const required = new Map()
  let cwd
  try {
    file(r.executable, constants.X_OK)
    if (createHash('sha256').update(readFileSync(r.executable)).digest('hex') !== r.executableDigest)
      return finish('infrastructure', 'wrong executable digest')
    file(r.isolationHelper, constants.X_OK)
    cwd = realpathSync(r.cwd)
    for (const dir of [r.configDir, r.tmpDir, ledger.directory])
      rmdirSync(mkdtempSync(join(dir, '.probe-')))
    if (!r.inputs?.length) return finish('infrastructure', 'no required inputs')
    out.inputs = r.inputs.map(path => ({ path: file(path, constants.R_OK), read: false }))
    for (const { path } of out.inputs) required.set(path, readFileSync(path))
    if (!takeSlot(ledger)) return finish('refused', 'allowance exhausted')
  } catch (error) {
    return finish('infrastructure', error.message)
  }

  // Keep consumed IDs until the terminal result. A duplicate invalidates earlier evidence.
  const uses = new Map()
  const denied = new Set()
  function permitted(name, input) {
    if (name !== 'Read' || typeof input?.file_path !== 'string') return
    try {
      const path = realpathSync(resolve(cwd, input.file_path))
      const rel = relative(cwd, path)
      if ((!rel.startsWith('../') && rel !== '..') || out.inputs.some(i => i.path === path))
        return path
    } catch { /* unresolved paths are denied */ }
  }
  async function canUseTool(name, input, { toolUseID }) {
    if (permitted(name, input)) return { behavior: 'allow', updatedInput: input }
    denied.add(toolUseID)
    out.denials.push({ name, toolUseID })
    return { behavior: 'deny', message: 'outside read policy' }
  }

  const abortController = new AbortController()
  let stopped, child, failure, result, rejected = false, mismatch = false
  let exited = false, cleanExit = false
  const termination = Promise.withResolvers()
  function stop(status) {
    if (stopped) return
    stopped = status
    termination.resolve()
    abortController.abort()
    if (child && child.exitCode === null && !child.signalCode) child.kill('SIGTERM')
  }
  const cancel = () => stop('cancelled')
  r.signal?.addEventListener('abort', cancel)
  const timeout = () => stop('incomplete')
  let timer = r.timeoutMs == null ? null : setTimeout(timeout, r.timeoutMs)
  try {
    const stream = query({ prompt: r.prompt, options: {
      pathToClaudeCodeExecutable: r.executable,
      spawnClaudeCodeProcess(options) {
        child = transport(options)
        out.starts++
        child.on('error', error => {
          failure = error
          termination.resolve()
        })
        child.once('exit', (code, signal) => {
          exited = true
          cleanExit = code === 0 && signal == null && !child.killed
          termination.resolve()
        })
        return child
      },
      env: { PATH: '/usr/bin:/bin', HOME: r.home, CLAUDE_CONFIG_DIR: r.configDir,
        TMPDIR: r.tmpDir, CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1' },
      cwd, model: r.model, resume: r.continues, maxTurns: r.maxTurns, abortController,
      outputFormat: { type: 'json_schema', schema: r.schema },
      tools: ['Read'], permissionMode: 'default', settingSources: [], mcpServers: {},
      strictMcpConfig: true, canUseTool,
    } })
    for await (const event of stream) {
      if (stopped) break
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
      const sameSession = typeof out.sessionId === 'string' && event.session_id === out.sessionId
      if (event.type === 'assistant') {
        if (event.error === 'rate_limit') rejected = true
        for (const block of event.message.content ?? []) {
          if (block.type !== 'tool_use') continue
          const { id, input, name } = block
          const path = input?.file_path
          const valid = sameSession && !event.error && typeof id === 'string' && id.trim() &&
            !uses.has(id) && required.has(path) && permitted(name, input) === path &&
            input.offset === undefined && input.limit === undefined && input.pages === undefined
          uses.set(id, valid ? { path, read: false } : null)
        }
      }
      if (event.type === 'user' && Array.isArray(event.message.content)) {
        const results = event.message.content.filter(block => block.type === 'tool_result')
        for (const block of results) {
          const id = block.tool_use_id
          const use = uses.get(id)
          if (!use || use.read || results.length !== 1 || !sameSession || event.error ||
              (block.is_error !== undefined && block.is_error !== false) ||
              typeof block.content !== 'string' || !block.content ||
              !completeRead(event.tool_use_result, use.path, required.get(use.path))) {
            uses.set(id, null)
          } else {
            use.read = true
          }
        }
      }
      if (event.type === 'result') {
        result = event
        out.usage = usage(event)
        // Leaving the iterator starts the SDK's two-second kill timer.
        // Keep the turn deadline and cancellation active until exit.
        timer ??= setTimeout(timeout, 30000)
        await termination.promise
        break
      }
      if (stopped) break
    }
  } catch (error) {
    failure ??= error
  } finally {
    clearTimeout(timer)
    r.signal?.removeEventListener('abort', cancel)
  }

  if (child && !exited && stopped) return finish('unknown', 'termination unconfirmed')
  const good = !failure && cleanExit && child.exitCode === 0 && !child.signalCode &&
    result?.is_error === false && result.subtype === 'success'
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
      (r.continues && r.continues !== out.sessionId)) return finish('unknown', reason)
  for (const [id, use] of uses)
    if (use?.read && !denied.has(id))
      for (const input of out.inputs)
        if (input.path === use.path) input.read = true
  if (out.inputs.some(i => !i.read)) return finish('unknown', 'missing read evidence')
  out.answer = result.structured_output
  return finish('answered')
}
