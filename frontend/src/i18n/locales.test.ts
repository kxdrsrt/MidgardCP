import { describe, expect, it } from 'vitest'

// Every language file next to en.json: same keys and the same {{placeholders}} as English.
const locales = import.meta.glob<Record<string, unknown>>('./*.json', { eager: true, import: 'default' })

function flatten(o: Record<string, unknown>, prefix = ''): Map<string, string> {
  const out = new Map<string, string>()
  for (const [k, v] of Object.entries(o)) {
    if (v && typeof v === 'object') for (const [kk, vv] of flatten(v as Record<string, unknown>, `${prefix}${k}.`)) out.set(kk, vv)
    else out.set(prefix + k, String(v))
  }
  return out
}

const placeholders = (s: string) => [...s.matchAll(/\{\{(\w+)\}\}/g)].map((m) => m[1]).sort()
// i18next plural forms differ per language (`_one`, `_few` …); compare them by their base key.
const base = (k: string) => k.replace(/_(zero|one|two|few|many|other)$/, '')

describe('translations', () => {
  const en = flatten(locales['./en.json'])
  for (const [file, data] of Object.entries(locales).filter(([f]) => f !== './en.json')) {
    it(`${file} matches en.json`, () => {
      const other = flatten(data)
      expect([...new Set([...other.keys()].map(base))].sort()).toEqual([...new Set([...en.keys()].map(base))].sort())
      for (const [k, v] of other) {
        const ref = en.get(k) ?? en.get(`${base(k)}_other`) ?? en.get(base(k)) ?? ''
        expect(placeholders(v), k).toEqual(placeholders(ref))
      }
    })
  }
})
