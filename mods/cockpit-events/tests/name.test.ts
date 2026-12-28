// The name tool (hooks/name.js, #3112): it hands cockpit-msg both values and this claude's CLAUDE_PID,
// and a call it cannot make reaches the model with the reason. The hook is called by hand with a $ of
// the test's own.
import { expect, test } from 'claude-code/testing'
import { name as serve } from '../hooks/name.js'

type Hook = (...args: unknown[]) => Promise<unknown>
type Ran = { exitCode: number; stdout: string; stderr: string }

test('the name tool runs cockpit-msg name for its own claude, and a refusal names why', async () => {
  let served: Hook = async () => undefined
  serve((_event: string, _match: unknown, hook: Hook) => {
    served = hook
    return { catch: () => undefined }
  }, '/cockpit-msg')
  const runs: unknown[] = []
  let ran: Ran = { exitCode: 0, stdout: 'Builder2\nDraws the cart\n', stderr: '' }
  const $ = {
    plugin: { root: '/mod' },
    process: {
      hookEnv: async () => ({ CLAUDE_PID: '42' }),
      run: async (argv: string[], init: { env: unknown }) => (runs.push([argv, init.env]), ran),
    },
  }
  const e = { tool: 'mcp__cockpit-events__name', name: 'Builder', description: 'Draws the cart' }
  expect(await served($, e)).toEqual({ result: 'This pane is named Builder2: Draws the cart' })
  expect(runs).toEqual([
    [['/mod/cockpit-msg', 'name', 'Builder', 'Draws the cart'], { CLAUDE_PID: '42' }],
  ])
  ran = { exitCode: 1, stdout: '', stderr: 'cockpit-tui: name: the user named this pane api\n' }
  expect(await served($, e)).toEqual({
    deny: 'Not named: cockpit-tui: name: the user named this pane api',
  })
  expect(await served($, { ...e, description: undefined })).toEqual({
    deny: 'Not named: name and description must each be a string.',
  })
  expect(await served($, { ...e, agentId: 'a-sub' })).toEqual({
    deny: 'Not named: a subagent does not name the pane.',
  })
  expect(runs).toHaveLength(2)
})
