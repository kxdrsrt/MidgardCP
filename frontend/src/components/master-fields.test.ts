import { describe, expect, it } from 'vitest'
import { gameMustDiffer } from './master-fields'

describe('gameMustDiffer', () => {
  it('asks for a game name or password only when the master value is fine for the site but not for the game', () => {
    expect(gameMustDiffer('Mave', 'secret1')).toEqual({ name: false, password: false })
    expect(gameMustDiffer('Ana Maria', 'secret1')).toEqual({ name: true, password: false })
    expect(gameMustDiffer('abc', 'secret1')).toEqual({ name: true, password: false })
    expect(gameMustDiffer('Mave', 'pässword')).toEqual({ name: false, password: true })
    expect(gameMustDiffer('Mave', 'a'.repeat(24))).toEqual({ name: false, password: true })
  })
  it('leaves values that are too short for the site alone (the server explains those)', () => {
    expect(gameMustDiffer('ab', 'secret1')).toEqual({ name: false, password: false })
    expect(gameMustDiffer('Mave', 'abc')).toEqual({ name: false, password: false })
    expect(gameMustDiffer('', '')).toEqual({ name: false, password: false })
  })
})
