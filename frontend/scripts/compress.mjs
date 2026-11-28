// Writes .br and .gz next to every compressible file in dist/ (served by the Rust binary, src/spa.rs).
// Only kept when they save at least 10 %.
import { readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { brotliCompressSync, constants, gzipSync } from 'node:zlib'

const dir = new URL('../dist/', import.meta.url).pathname
const compressible = /\.(js|mjs|css|html|svg|json|txt|webmanifest)$/

function* files(d) {
  for (const name of readdirSync(d)) {
    const p = join(d, name)
    if (statSync(p).isDirectory()) yield* files(p)
    else yield p
  }
}

let saved = 0
for (const file of files(dir)) {
  if (!compressible.test(file)) continue
  const raw = readFileSync(file)
  if (raw.length < 1024) continue
  const variants = [
    ['.br', brotliCompressSync(raw, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: raw.length } })],
    ['.gz', gzipSync(raw, { level: 9 })],
  ]
  for (const [ext, data] of variants) {
    if (data.length > raw.length * 0.9) continue
    writeFileSync(file + ext, data)
    if (ext === '.br') saved += raw.length - data.length
  }
}
console.log(`compress: brotli saves ${(saved / 1024).toFixed(0)} KiB`)
