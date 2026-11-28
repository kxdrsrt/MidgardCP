import { describe, expect, it } from 'vitest'
import { putOn, totals } from './shop'

const piece = (id: string, ...slots: string[]) => ({ id, slots })

describe('outfit', () => {
  const helm = piece('helm', 'top', 'low')
  const glasses = piece('glasses', 'mid')
  const wings = piece('wings', 'garment')
  it('wears pieces in different slots together', () => {
    expect(putOn(putOn(putOn([], helm), glasses), wings).map((p) => p.id)).toEqual(['helm', 'glasses', 'wings'])
  })
  it('takes off what shares a slot with the new piece', () => {
    const outfit = [helm, glasses, wings]
    expect(putOn(outfit, piece('pipe', 'low')).map((p) => p.id)).toEqual(['glasses', 'wings', 'pipe'])
    expect(putOn(outfit, piece('mask', 'mid', 'low')).map((p) => p.id)).toEqual(['wings', 'mask'])
  })
  it('moves a piece worn again to the end', () => {
    expect(putOn([helm, glasses], helm).map((p) => p.id)).toEqual(['glasses', 'helm'])
  })
})

describe('totals', () => {
  it('adds up per currency', () => {
    expect(totals([
      { currency: 'credits', price: 100 },
      { currency: 'vote', price: 5 },
      { currency: 'credits', price: 50 },
    ])).toEqual([{ currency: 'credits', price: 150 }, { currency: 'vote', price: 5 }])
    expect(totals([])).toEqual([])
  })
})
