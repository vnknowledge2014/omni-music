import { describe, it, expect } from 'vitest'
import { isYouTubeUrl, formatViewCount } from '../lib/youtubeUtils'

describe('isYouTubeUrl', () => {
  it('identifies standard YouTube URLs', () => {
    expect(isYouTubeUrl('https://www.youtube.com/watch?v=dQw4w9WgXcQ')).toBe(true)
    expect(isYouTubeUrl('https://youtube.com/watch?v=dQw4w9WgXcQ')).toBe(true)
  })

  it('identifies YouTube Music URLs', () => {
    expect(isYouTubeUrl('https://music.youtube.com/watch?v=dQw4w9WgXcQ')).toBe(true)
  })

  it('identifies youtu.be short URLs', () => {
    expect(isYouTubeUrl('https://youtu.be/dQw4w9WgXcQ')).toBe(true)
  })

  it('rejects regular text queries', () => {
    expect(isYouTubeUrl('Never gonna give you up')).toBe(false)
    expect(isYouTubeUrl('youtube search')).toBe(false)
    expect(isYouTubeUrl('https://google.com')).toBe(false)
  })
})

describe('formatViewCount', () => {
  it('formats thousands (K)', () => {
    expect(formatViewCount(1500)).toBe('1.5K')
    expect(formatViewCount(999900)).toBe('999.9K')
  })

  it('formats millions (M)', () => {
    expect(formatViewCount(1000000)).toBe('1.0M')
    expect(formatViewCount(2500000)).toBe('2.5M')
  })

  it('formats billions (B)', () => {
    expect(formatViewCount(1500000000)).toBe('1.5B')
  })

  it('leaves small numbers as is', () => {
    expect(formatViewCount(999)).toBe('999')
    expect(formatViewCount(42)).toBe('42')
  })
})
