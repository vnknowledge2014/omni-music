import { describe, it, expect } from 'vitest'
import {
  normalizeString,
  isAlreadyDownloaded,
  formatShazamError,
  ShazamStateMachine,
  type ShazamResult,
} from '../lib/shazamUtils'

describe('Shazam String Normalization & Deduplication', () => {
  it('normalizes casing and symbols', () => {
    expect(normalizeString('Rock & Roll')).toBe('rockandroll')
    expect(normalizeString('Black & White (Deluxe Edition)')).toBe('blackandwhite')
    expect(normalizeString('Song [Official Music Video]')).toBe('song')
    expect(normalizeString("Don't Stop Believin'!")).toBe('dontstopbelievin')
    expect(normalizeString('Track #1 - Stereo / 2024')).toBe('track1stereo2024')
    expect(normalizeString('')).toBe('')
  })

  it('correctly deduplicates already downloaded tracks', () => {
    const library = [
      { title: 'Shape of You', artist: 'Ed Sheeran' },
      { title: 'Blinding Lights', artist: 'The Weeknd' },
      { title: 'Rock and Roll', artist: 'Led Zeppelin' },
    ]

    const result1: ShazamResult = {
      title: 'Shape of You (Official Audio)',
      artist: 'Ed Sheeran',
      album: 'Divide',
      cover_url: '',
      shazam_url: '',
      isrc: '',
    }
    expect(isAlreadyDownloaded(result1, library)).toBe(true)

    const result2: ShazamResult = {
      title: 'Rock & Roll [Remastered]',
      artist: 'Led Zeppelin',
      album: 'Led Zeppelin IV',
      cover_url: '',
      shazam_url: '',
      isrc: '',
    }
    expect(isAlreadyDownloaded(result2, library)).toBe(true)

    const resultNew: ShazamResult = {
      title: 'Starboy',
      artist: 'The Weeknd',
      album: 'Starboy',
      cover_url: '',
      shazam_url: '',
      isrc: '',
    }
    expect(isAlreadyDownloaded(resultNew, library)).toBe(false)

    expect(isAlreadyDownloaded(null, library)).toBe(false)
    expect(isAlreadyDownloaded(result1, [])).toBe(false)
    expect(isAlreadyDownloaded(result1, null as any)).toBe(false)
  })

  it('preserves Unicode letters and numbers across CJK, Vietnamese, and accented Latin', () => {
    // Chinese
    expect(normalizeString('七里香')).toBe('七里香')
    expect(normalizeString('晴天 (Live 版)')).toBe('晴天')
    expect(normalizeString('周杰伦 & 蔡依林')).toBe('周杰伦and蔡依林')

    // Vietnamese
    expect(normalizeString('Đừng Làm Trái Tim Anh Đau')).toBe('đừnglàmtráitimanhđau')
    expect(normalizeString('Cắt Đôi Nỗi Sầu [Remix]')).toBe('cắtđôinỗisầu')
    expect(normalizeString('Sơn Tùng M-TP')).toBe('sơntùngmtp')

    // Japanese
    expect(normalizeString('夜に駆ける')).toBe('夜に駆ける')
    expect(normalizeString('Lemon (2020 Remaster)')).toBe('lemon')

    // Accented European / Spanish / French
    expect(normalizeString('Despacito (feat. Daddy Yankee)')).toBe('despacito')
    expect(normalizeString('Café & Thé')).toBe('caféandthé')

    // Null and non-string handling
    expect(normalizeString(null)).toBe('')
    expect(normalizeString(undefined)).toBe('')
    expect(normalizeString(123 as any)).toBe('')
  })

  it('correctly deduplicates and avoids collisions with non-ASCII and Unicode tracks', () => {
    const library = [
      { title: '七里香', artist: '周杰伦' },
      { title: 'Đừng Làm Trái Tim Anh Đau', artist: 'Sơn Tùng M-TP' },
      { title: '夜に駆ける', artist: 'YOASOBI' },
    ]

    // Matches Chinese track with brackets removed
    expect(
      isAlreadyDownloaded(
        { title: '七里香 (Official MV)', artist: '周杰伦' },
        library
      )
    ).toBe(true)

    // Different Chinese track by same artist does NOT match (no empty-string collision)
    expect(
      isAlreadyDownloaded(
        { title: '晴天', artist: '周杰伦' },
        library
      )
    ).toBe(false)

    // Same title by different artist does NOT match
    expect(
      isAlreadyDownloaded(
        { title: '七里香', artist: 'Unknown Artist' },
        library
      )
    ).toBe(false)

    // Matches Vietnamese track with punctuation differences
    expect(
      isAlreadyDownloaded(
        { title: 'Đừng Làm Trái Tim Anh Đau!', artist: 'Sơn Tùng M-TP' },
        library
      )
    ).toBe(true)
  })

  it('handles null, undefined, empty, and malformed inputs with null safety', () => {
    const library = [
      { title: 'Shape of You', artist: 'Ed Sheeran' },
      { title: '', artist: '' },
      { title: undefined, artist: undefined } as any,
      null as any,
    ]

    // Result with empty or whitespace or non-alphanumeric string should not match
    expect(isAlreadyDownloaded({ title: '', artist: 'Ed Sheeran' }, library)).toBe(false)
    expect(isAlreadyDownloaded({ title: 'Shape of You', artist: '' }, library)).toBe(false)
    expect(isAlreadyDownloaded({ title: '???', artist: '***' }, library)).toBe(false)
    expect(isAlreadyDownloaded({ title: undefined, artist: undefined }, library)).toBe(false)

    // Malformed library entries do not cause crash or false-positive matches
    expect(isAlreadyDownloaded({ title: 'Shape of You', artist: 'Ed Sheeran' }, library)).toBe(true)
    expect(isAlreadyDownloaded({ title: 'Unknown', artist: 'Unknown' }, library)).toBe(false)
  })
})

describe('Shazam State Transitions & Guardrails', () => {
  it('starts in idle state', () => {
    const sm = new ShazamStateMachine()
    expect(sm.state).toBe('idle')
  })

  it('follows valid linear recognition lifecycle: idle -> listening -> processing -> found', () => {
    const sm = new ShazamStateMachine()
    expect(sm.start()).toBe(true)
    expect(sm.state).toBe('listening')

    expect(sm.process()).toBe(true)
    expect(sm.state).toBe('processing')

    expect(sm.found()).toBe(true)
    expect(sm.state).toBe('found')
  })

  it('follows valid recognition lifecycle: idle -> listening -> processing -> not_found', () => {
    const sm = new ShazamStateMachine()
    sm.start()
    sm.process()
    expect(sm.notFound()).toBe(true)
    expect(sm.state).toBe('not_found')
  })

  it('rejects invalid state machine transitions', () => {
    const sm = new ShazamStateMachine()
    // From idle, cannot jump straight to processing, found, or not_found
    expect(sm.process()).toBe(false)
    expect(sm.state).toBe('idle')

    expect(sm.found()).toBe(false)
    expect(sm.state).toBe('idle')

    expect(sm.notFound()).toBe(false)
    expect(sm.state).toBe('idle')

    // From listening, cannot jump straight to found or not_found without processing
    sm.start()
    expect(sm.state).toBe('listening')
    expect(sm.start()).toBe(false) // cannot start while listening
    expect(sm.found()).toBe(false)
    expect(sm.notFound()).toBe(false)
    expect(sm.state).toBe('listening')

    // Transition to processing
    sm.process()
    expect(sm.state).toBe('processing')
    expect(sm.start()).toBe(false) // cannot start while processing
    expect(sm.process()).toBe(false) // cannot double process
    expect(sm.state).toBe('processing')

    // Settle in found
    sm.found()
    expect(sm.state).toBe('found')
    expect(sm.process()).toBe(false) // cannot process from found
    expect(sm.found()).toBe(false) // cannot double found

    // From found, starting a new search is allowed
    expect(sm.start()).toBe(true)
    expect(sm.state).toBe('listening')
  })

  it('supports cancellation and error transitions from any active state', () => {
    const sm = new ShazamStateMachine()
    sm.start()
    sm.cancel()
    expect(sm.state).toBe('idle')

    sm.start()
    sm.process()
    sm.error()
    expect(sm.state).toBe('error')

    // Can start new recognition from error state
    expect(sm.start()).toBe(true)
    expect(sm.state).toBe('listening')
  })

  it('strips BackendError and Error prefixes in formatShazamError', () => {
    expect(formatShazamError('BackendError: Recording appears to be silent.')).toBe(
      'Recording appears to be silent.',
    )
    expect(formatShazamError(new Error('Error: No microphone detected.'))).toBe(
      'No microphone detected.',
    )
    expect(formatShazamError('  Raw failure  ')).toBe('Raw failure')
    expect(formatShazamError(null, 'Fallback msg')).toBe('Fallback msg')
    expect(formatShazamError('BackendError:   ', 'Fallback msg')).toBe('Fallback msg')
  })
})
