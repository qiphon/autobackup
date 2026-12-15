import { readFileSync } from 'node:fs'
import { expect, it } from 'vitest'

it('resolves the HarmonyOS launcher label from the default app resources', () => {
  const read = path => JSON.parse(readFileSync('harmony/AppScope/' + path, 'utf8'))
  const { app } = read('app.json5')
  expect(app.label).toMatch(/^\$string:[0-9a-zA-Z_.]+$/)
  const { string } = read('resources/base/element/string.json')
  const name = app.label.slice('$string:'.length)
  expect(string.find(entry => entry.name === name)?.value).toBe('AutoBackup')
})
