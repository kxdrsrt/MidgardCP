import { describe, expect, it } from 'vitest'
import { packageBonus, packageIcon, roleColor, tierStanding } from './donate'

const pkg = (id: string, amount: number, credits: number, icon: string | null = null) => ({ id, amount, credits, icon, highlight: false })

describe('donation packages', () => {
  const all = [pkg('l', 2500, 3000), pkg('s', 500, 500), pkg('m', 1000, 1100)]
  it('picks pictures by price unless staff chose one', () => {
    expect(all.map((p) => packageIcon(all, p))).toEqual(['crown', 'coins', 'chest'])
    expect(packageIcon(all, pkg('m', 1000, 1100, 'gem'))).toBe('gem')
    expect(packageIcon([pkg('a', 1, 1)], pkg('a', 1, 1))).toBe('coins')
  })
  it('shows the bonus against the cheapest package', () => {
    expect(all.map((p) => packageBonus(all, p))).toEqual([20, 0, 10])
    expect(packageBonus([pkg('a', 500, 500), pkg('b', 1000, 990)], pkg('b', 1000, 990))).toBe(0)
  })
})

describe('donor tiers', () => {
  const tiers = [{ name: 'Patron', min_total: 2000 }, { name: 'Supporter', min_total: 500 }]
  it('finds the tier reached and the next one', () => {
    const at = (total: number) => {
      const s = tierStanding(tiers, total)
      return [s.current?.name ?? null, s.next?.name ?? null]
    }
    expect(at(0)).toEqual([null, 'Supporter'])
    expect(at(500)).toEqual(['Supporter', 'Patron'])
    expect(at(1999)).toEqual(['Supporter', 'Patron'])
    expect(at(5000)).toEqual(['Patron', null])
  })
  it('writes Discord colours as CSS', () => {
    expect(roleColor(3447003)).toBe('#3498db')
    expect(roleColor(255)).toBe('#0000ff')
    expect(roleColor(0)).toBeUndefined()
  })
})
