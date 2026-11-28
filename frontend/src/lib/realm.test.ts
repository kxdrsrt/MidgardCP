import { describe, expect, it } from 'vitest'
import { shortRealmName } from './realm'

describe('shortRealmName', () => {
  it('drops the site name in front of the realm name', () => {
    expect(shortRealmName('BurningRO HR', 'BurningRO')).toBe('HR')
    expect(shortRealmName('BurningRO M-LR', 'burningro')).toBe('M-LR')
    expect(shortRealmName('BurningRO · Mid Rate', 'BurningRO')).toBe('Mid Rate')
  })
  it('keeps other names, shortens long ones, never returns nothing', () => {
    expect(shortRealmName('Alpha', 'BurningRO')).toBe('Alpha')
    expect(shortRealmName('Alpha', undefined)).toBe('Alpha')
    expect(shortRealmName('A very long realm name', null)).toBe('A very long…')
    expect(shortRealmName('BurningRO', 'BurningRO')).toBe('BurningRO')
  })
})
