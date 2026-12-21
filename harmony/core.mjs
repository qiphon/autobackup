import { createCommands } from './commands.mjs'
const waiting = new Map()
let serial = 0
globalThis.completeNative = (id, ok, value) => {
  const pair = waiting.get(id)
  waiting.delete(id)
  if (pair) pair[ok ? 0 : 1](value)
}
function native(action, args = {}) {
  return new Promise((resolve,reject) => {
    const id = ++serial
    waiting.set(id,[resolve,reject])
    try { globalThis.AutoBackup.call(id, action, JSON.stringify(args)) }
    catch { waiting.delete(id); reject('鸿蒙服务未连接') }
  })
}
export const invoke = createCommands(native)
export const convertFileSrc = path => path

// Tauri progress channels are unavailable on ArkWeb. Drive streams directly.
export class Channel { constructor() { throw new Error('当前平台不支持 Tauri 通道') } }
