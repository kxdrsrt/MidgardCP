// M2 acceptance (docs/10-roadmap.md): setup → administrator with 2FA → player registers and confirms by mail →
// game account in the HR realm → the real rAthena login server accepts it (MD5). Run with ../scripts/e2e.sh.
import { createHmac } from 'node:crypto'
import { Socket } from 'node:net'
import { type Page, expect, test } from '@playwright/test'

const env = (name: string) => {
  const v = process.env[name]
  if (!v) throw new Error(`${name} is not set (use scripts/e2e.sh)`)
  return v
}
const MAILPIT = process.env.MAILPIT_URL ?? 'http://127.0.0.1:58025'
const run = Date.now().toString(36)

function base32(s: string): Buffer {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  let bits = ''
  for (const c of s.replace(/=+$/, '')) bits += alphabet.indexOf(c).toString(2).padStart(5, '0')
  const out = []
  for (let i = 0; i + 8 <= bits.length; i += 8) out.push(parseInt(bits.slice(i, i + 8), 2))
  return Buffer.from(out)
}

/** RFC 6238 code for `secret` at the current 30 s step. */
function totp(secret: string): string {
  const counter = Buffer.alloc(8)
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000)))
  const h = createHmac('sha1', base32(secret)).update(counter).digest()
  const o = h[h.length - 1] & 15
  return ((h.readUInt32BE(o) & 0x7fffffff) % 1_000_000).toString().padStart(6, '0')
}

/** A code not used before: the server accepts each time step once. */
async function freshTotp(secret: string, used: Set<string>): Promise<string> {
  for (;;) {
    const c = totp(secret)
    if (!used.has(c)) {
      used.add(c)
      return c
    }
    await new Promise((r) => setTimeout(r, 1000))
  }
}

async function mailLink(to: string, path: string): Promise<string> {
  for (let i = 0; i < 50; i++) {
    const res = await fetch(`${MAILPIT}/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`)
    const list = (await res.json()) as { messages?: { ID: string }[] }
    if (list.messages?.length) {
      const msg = (await (await fetch(`${MAILPIT}/api/v1/message/${list.messages[0].ID}`)).json()) as { Text: string }
      const m = msg.Text.match(new RegExp(`https?://\\S+${path}\\?token=[\\w-]+`))
      if (m) return m[0]
    }
    await new Promise((r) => setTimeout(r, 200))
  }
  throw new Error(`no mail for ${to}`)
}

/** The link (`…/magic#token`) and the 6 digits (in the text: "Or enter this code: 123 456") of the newest sign-in mail to `to`. */
async function signInMail(to: string, after: number): Promise<{ link: string; code: string }> {
  for (let i = 0; i < 50; i++) {
    const res = await fetch(`${MAILPIT}/api/v1/search?query=${encodeURIComponent(`to:"${to}" subject:"Sign in"`)}`)
    const list = (await res.json()) as { messages?: { ID: string; Subject: string; Created: string }[] }
    const m = list.messages?.find((x) => Date.parse(x.Created) >= after)
    if (m) {
      const msg = (await (await fetch(`${MAILPIT}/api/v1/message/${m.ID}`)).json()) as { Text: string }
      const link = msg.Text.match(/https?:\/\/\S+\/magic#[\w-]+/)?.[0]
      const code = msg.Text.match(/code:\s*(\d{3} ?\d{3})/)?.[1].replace(/\D/g, '') ?? ''
      if (link && code.length === 6) return { link, code }
    }
    await new Promise((r) => setTimeout(r, 200))
  }
  throw new Error(`no sign-in mail for ${to}`)
}

type LoginAnswer = { packet: number; code: number }

/** CA_LOGIN (0x0064) to the login server; returns the answer's packet id and result code. */
function gameLogin(userid: string, password: string): Promise<LoginAnswer> {
  const [host, port] = env('LOGIN_SERVER').split(':')
  const p = Buffer.alloc(55)
  p.writeUInt16LE(0x0064, 0)
  p.writeUInt32LE(20180620, 2)
  p.write(userid, 6, 23, 'latin1')
  p.write(password, 30, 23, 'latin1')
  return new Promise((resolve, reject) => {
    const s = new Socket()
    let buf = Buffer.alloc(0)
    s.setTimeout(5000, () => reject(new Error('login server timeout')))
    s.on('error', reject)
    s.on('data', (d) => {
      buf = Buffer.concat([buf, d])
      if (buf.length < 3) return
      const packet = buf.readUInt16LE(0)
      const code = packet === 0x083e ? buf.readUInt32LE(2) : buf.readUInt8(2)
      s.destroy()
      resolve({ packet, code })
    })
    s.connect(Number(port), host, () => s.write(p))
  })
}

const fill = (page: Page, id: string, value: string) => page.locator(`#${id}`).fill(value)

test('setup, 2FA, registration and an in-game login with the new game account', async ({ page, browser, baseURL }) => {
  const used = new Set<string>()
  const adminMail = `admin-${run}@e2e.test`

  // 1. First start with the token from the server log.
  await page.goto('/setup')
  await fill(page, 'token', env('SETUP_TOKEN'))
  await fill(page, 'email', adminMail)
  await fill(page, 'name', 'Admin')
  await fill(page, 'password', 'a long admin password')
  // A typo in the repeated password is caught before anything is sent.
  await fill(page, 'password2', 'a long admin passwort')
  await page.getByRole('button', { name: 'Create administrator' }).click()
  await expect(page.getByRole('alert')).toContainText('do not match')
  await expect(page).toHaveURL(/\/setup$/)
  await fill(page, 'password2', 'a long admin password')
  await page.getByRole('button', { name: 'Create administrator' }).click()
  await expect(page).toHaveURL(/\/me\/security$/)

  // 2. The administrator turns on 2FA and gets ten recovery codes.
  await page.getByRole('button', { name: 'Set up' }).click()
  const secret = (await page.locator('code').first().textContent())!.trim()
  await fill(page, 'totp', await freshTotp(secret, used))
  await page.getByRole('button', { name: 'Confirm' }).click()
  await expect(page.getByRole('main').getByRole('listitem')).toHaveCount(10)

  // Signing in again needs the second factor.
  await page.getByRole('button', { name: 'Admin' }).click()
  await page.getByRole('menuitem', { name: 'Sign out' }).click()
  await page.goto('/login')
  await fill(page, 'email', adminMail)
  await fill(page, 'password', 'a long admin password')
  await page.getByRole('button', { name: 'Sign in', exact: true }).click()
  await fill(page, 'code', await freshTotp(secret, used))
  await page.getByRole('button', { name: 'Confirm' }).click()
  await expect(page).toHaveURL(/\/me$/)

  // 3. A player registers in another browser, confirms by mail and signs in.
  const player = await (await browser.newContext({ baseURL, locale: 'en-US' })).newPage()
  const playerMail = `player-${run}@e2e.test`
  // The master account's name is also the name of its game account (made once the address is confirmed).
  const userid = `e2e${run}`.slice(0, 23)
  await player.goto('/register')
  await fill(player, 'email', playerMail)
  await fill(player, 'username', userid)
  await fill(player, 'password', 'player-password-1')
  await player.getByRole('button', { name: 'Create account' }).click()
  await expect(player.getByRole('status')).toContainText(playerMail)
  // The link proves the mailbox: confirming also signs the person in.
  await player.goto(await mailLink(playerMail, '/verify'))
  await expect(player).toHaveURL(/\/me$/)
  await player.getByRole('button', { name: userid }).click()
  await player.getByRole('menuitem', { name: 'Sign out' }).click()
  // Sign in with the link from an e-mail instead of the password (the code in the same mail is the fallback).
  await player.goto('/login')
  await player.getByRole('button', { name: 'Sign in with magic link' }).click()
  await fill(player, 'email', playerMail)
  const asked = Date.now() - 1000
  await player.getByRole('button', { name: 'Send magic link' }).click()
  await expect(player.getByText('Check your inbox')).toBeVisible()
  const { link } = await signInMail(playerMail, asked)
  await player.goto(link)
  // The page signs in by itself (the button only appears when that failed).
  await expect(player).toHaveURL(/\/me$/)

  // 4. The game account in the HR realm (the first configured realm) exists already: same name, master password.
  await player.goto('/me/accounts')
  await expect(player.getByRole('cell', { name: userid })).toBeVisible()

  // 5. The real login server: a wrong password is refused, the right one accepted.
  const wrong = await gameLogin(userid, 'wrongpass')
  expect([0x006a, 0x083e]).toContain(wrong.packet)
  expect(wrong.code).toBe(1) // incorrect password
  // Accepted: the server list (0x0AC4/0x0069), or 0x0081 code 1 "server closed" when no char server runs.
  const ok = await gameLogin(userid, 'player-password-1')
  const accepted = ok.packet === 0x0ac4 || ok.packet === 0x0069 || (ok.packet === 0x0081 && ok.code === 1)
  expect(accepted, `answer 0x${ok.packet.toString(16)} code ${ok.code}`).toBe(true)
})
