import { describe, expect, it } from 'vitest'
import { parseIpPattern } from './ip-pattern'

describe('parseIpPattern', () => {
  it('matches the server rules', () => {
    expect(parseIpPattern('203.0.113.7/24')).toEqual({ pattern: '203.0.113.*', addresses: 256 })
    expect(parseIpPattern('10.*')).toEqual({ pattern: '10.*.*.*', addresses: 16_777_216 })
    expect(parseIpPattern('1.2.3.4')).toEqual({ pattern: '1.2.3.4', addresses: 1 })
    for (const bad of ['*.*.*.*', '1.2.3', '1.*.3.*', '1.2.3.256', '1.2.3.4/20', '']) expect(parseIpPattern(bad)).toBeNull()
  })
})
