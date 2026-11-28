import { describe, expect, it } from 'vitest'
import { socialKind } from './social-icon'

describe('socialKind', () => {
  it('knows the usual networks by their address', () => {
    expect(socialKind('https://discord.gg/abc')).toBe('discord')
    expect(socialKind('https://www.youtube.com/@x')).toBe('youtube')
    expect(socialKind('https://youtu.be/x')).toBe('youtube')
    expect(socialKind('https://twitter.com/x')).toBe('x')
    expect(socialKind('https://board.burningro.com/')).toBe('forum')
  })
  it('does not mistake look-alike hosts', () => {
    expect(socialKind('https://evil-discord.gg.example.org/')).toBeNull()
    expect(socialKind('https://notyoutube.com/')).toBeNull()
    expect(socialKind('https://example.org/discord.gg')).toBeNull()
    expect(socialKind('not a url')).toBeNull()
  })
})
