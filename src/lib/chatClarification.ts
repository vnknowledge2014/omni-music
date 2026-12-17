export interface ChatClarificationOption {
  id: string
  label: string
  description?: string | null
  reply_text: string
  recommended: boolean
}

export interface ChatClarification {
  question: string
  reason?: string | null
  missing_slots: string[]
  options: ChatClarificationOption[]
  allow_free_text: boolean
  round: number
  max_rounds: number
}

export function normalizeClarificationPayload(raw: unknown): ChatClarification | null {
  if (!raw || typeof raw !== 'object') return null
  const obj = raw as Record<string, unknown>
  const question = typeof obj.question === 'string' ? obj.question.trim() : ''
  const rawOptions = Array.isArray(obj.options) ? obj.options : []
  const options: ChatClarificationOption[] = []

  for (let i = 0; i < rawOptions.length; i += 1) {
    const item = rawOptions[i]
    if (!item || typeof item !== 'object') continue
    const rec = item as Record<string, unknown>
    const label = typeof rec.label === 'string' ? rec.label.trim() : ''
    if (!label) continue
    const idRaw = typeof rec.id === 'string' ? rec.id.trim() : ''
    const descRaw = typeof rec.description === 'string' ? rec.description.trim() : ''
    const replyRaw =
      typeof rec.reply_text === 'string'
        ? rec.reply_text.trim()
        : typeof rec.replyText === 'string'
          ? rec.replyText.trim()
          : ''
    options.push({
      id: idRaw || `opt_${i + 1}`,
      label,
      ...(descRaw ? { description: descRaw } : {}),
      reply_text: replyRaw || label,
      recommended: rec.recommended === true,
    })
    if (options.length === 4) break
  }

  if (!question || options.length === 0) {
    return null
  }

  let foundRecommended = false
  for (const opt of options) {
    if (opt.recommended && !foundRecommended) {
      foundRecommended = true
    } else {
      opt.recommended = false
    }
  }
  if (!foundRecommended) {
    options[0].recommended = true
  }

  const reason = typeof obj.reason === 'string' && obj.reason.trim() ? obj.reason.trim() : undefined
  const rawSlots = Array.isArray(obj.missing_slots)
    ? obj.missing_slots
    : Array.isArray(obj.missingSlots)
      ? obj.missingSlots
      : []
  const missing_slots = rawSlots
    .filter((s): s is string => typeof s === 'string' && s.trim().length > 0)
    .map((s) => s.trim())

  const roundRaw = typeof obj.round === 'number' && Number.isFinite(obj.round) ? Math.max(1, Math.trunc(obj.round)) : 1
  const maxRaw =
    typeof obj.max_rounds === 'number' && Number.isFinite(obj.max_rounds)
      ? Math.max(roundRaw, Math.trunc(obj.max_rounds))
      : typeof obj.maxRounds === 'number' && Number.isFinite(obj.maxRounds)
        ? Math.max(roundRaw, Math.trunc(obj.maxRounds))
        : 2
  const allowFreeRaw =
    typeof obj.allow_free_text === 'boolean'
      ? obj.allow_free_text
      : typeof obj.allowFreeText === 'boolean'
        ? obj.allowFreeText
        : true

  return {
    question,
    ...(reason ? { reason } : {}),
    missing_slots,
    options,
    allow_free_text: allowFreeRaw,
    round: roundRaw,
    max_rounds: maxRaw,
  }
}

export function parseMessageMetadata(metadataJson?: string | null): {
  source: 'system_one' | 'llm'
  clarification?: ChatClarification
} {
  if (!metadataJson) return { source: 'llm' }
  try {
    const meta = JSON.parse(metadataJson) as Record<string, unknown>
    const source: 'system_one' | 'llm' = meta.source === 'system_one' ? 'system_one' : 'llm'
    const clarification = normalizeClarificationPayload(meta.clarification) ?? undefined
    return clarification ? { source, clarification } : { source }
  } catch {
    return { source: 'llm' }
  }
}
