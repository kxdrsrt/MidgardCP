import { describe, expect, it } from 'vitest'
import ember from '../../../themes/ember.json'
import midgard from '../../../themes/midgard.json'
import { CONTRAST_CHECKS, contrast, parseColor, toHex } from './color'

describe('theme colours', () => {
  it('converts OKLCH and hex like the browser', () => {
    expect(toHex(parseColor('oklch(1 0 0)')!)).toBe('#ffffff')
    expect(toHex(parseColor('#1a2b3c')!)).toBe('#1a2b3c')
    expect(parseColor('red')).toBeNull()
    // Measured earlier against the rendered page (docs/08 §4): amber on the dark surface.
    expect(contrast('oklch(0.80 0.14 75)', 'oklch(0.205 0.014 260)')).toBeCloseTo(9.41, 1)
  })

  it.each([midgard, ember])('preset $id passes every contrast check in both appearances', (p) => {
    for (const mode of ['dark', 'light'] as const) {
      const v: Record<string, string> = mode === 'dark' ? p.dark : { ...p.dark, ...p.light }
      for (const [fg, bg, min] of CONTRAST_CHECKS) {
        expect(contrast(v[fg], v[bg]), `${p.id} ${mode} ${fg}/${bg}`).toBeGreaterThanOrEqual(min)
      }
    }
  })
})
