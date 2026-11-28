import { describe, expect, it } from 'vitest'
import { parseClientLine } from './client-text'

describe('parseClientLine', () => {
  it('splits at ^RRGGBB, ^000000 is the normal colour', () => {
    expect(parseClientLine('Heal:^009900 45 - 65^000000 HP')).toEqual([
      { color: null, text: 'Heal:' },
      { color: '009900', text: ' 45 - 65' },
      { color: null, text: ' HP' },
    ])
    expect(parseClientLine('^FFFFFF_^000000')).toEqual([{ color: 'ffffff', text: '_' }])
    expect(parseClientLine('100^% sure ^12345')).toEqual([{ color: null, text: '100^% sure ^12345' }])
    expect(parseClientLine('')).toEqual([])
  })
})
