import { describe, it, expect } from 'vitest'
import { computeSystemOneHeuristic } from '../lib/audio.svelte'

describe('Auto-EQ System-1 Heuristic Profiles', () => {
  it('returns bass-heavy curve for hip-hop / rap / trap / edm', () => {
    const hiphop = computeSystemOneHeuristic({
      title: 'Sicko Mode',
      artist: 'Travis Scott',
      genre: 'Hip-Hop / Rap',
    })
    expect(hiphop.length).toBe(10)
    expect(hiphop[0]).toBe(3.5) // 32Hz sub-bass boost
    expect(hiphop[1]).toBe(4.0) // 64Hz bass punch
    expect(hiphop[9]).toBe(3.2) // 16kHz air

    const edm = computeSystemOneHeuristic({
      title: 'Levels',
      artist: 'Avicii',
      genre: 'EDM / Dance',
    })
    expect(edm).toEqual(hiphop)
  })

  it('returns guitar/presence emphasized curve for rock and metal', () => {
    const rock = computeSystemOneHeuristic({
      title: 'Enter Sandman',
      artist: 'Metallica',
      genre: 'Heavy Metal / Hard Rock',
    })
    expect(rock.length).toBe(10)
    expect(rock[1]).toBe(3.0) // 64Hz punch
    expect(rock[6]).toBe(2.6) // 2kHz guitar presence
    expect(rock[7]).toBe(3.2) // 4kHz attack
  })

  it('returns vocal/clarity emphasized curve for acoustic / folk / classical / jazz', () => {
    const acoustic = computeSystemOneHeuristic({
      title: 'Someone Like You',
      artist: 'Adele',
      genre: 'Acoustic / Piano Ballad',
    })
    expect(acoustic.length).toBe(10)
    expect(acoustic[0]).toBe(1.5)
    expect(acoustic[5]).toBe(1.4) // 1kHz vocal body
    expect(acoustic[6]).toBe(2.2) // 2kHz intelligibility
    expect(acoustic[8]).toBe(3.2) // 8kHz sparkle
  })

  it('returns balanced synth curve for pop / r&b / soul', () => {
    const pop = computeSystemOneHeuristic({
      title: 'Blinding Lights',
      artist: 'The Weeknd',
      genre: 'Synthpop / R&B',
    })
    expect(pop.length).toBe(10)
    expect(pop[0]).toBe(2.0)
    expect(pop[1]).toBe(2.5)
    expect(pop[6]).toBe(2.0)
  })

  it('falls back to gentle balanced curve for unknown genre', () => {
    const unknown = computeSystemOneHeuristic({
      title: 'Unknown Title',
      artist: 'Unknown Artist',
      genre: '',
    })
    expect(unknown.length).toBe(10)
    expect(unknown).toEqual([1.5, 1.5, 0.5, 0, 0, 0, 0.5, 1.5, 1.5, 1.0])
  })
})
