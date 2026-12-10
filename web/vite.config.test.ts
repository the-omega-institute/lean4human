import assert from 'node:assert/strict'
import test from 'node:test'

// Load the same config that each development server evaluates at process startup.
test('HTTP and WebSocket API traffic follows the backend port', async () => {
  const previous = process.env.PORT
  try {
    for (const port of [undefined, '3101']) {
      if (port === undefined) delete process.env.PORT
      else process.env.PORT = port
      const url = new URL('./vite.config.ts', import.meta.url)
      url.searchParams.set('instance', port ?? 'default')
      const { default: config } = await import(url.href)
      assert.deepEqual(config.server.proxy['/api'], {
        target: 'http://127.0.0.1:' + (port ?? '3001'),
        ws: true,
      })
      assert.equal(config.server.proxy['/og'].target, 'http://127.0.0.1:' + (port ?? '3001'))
      assert.equal(config.server.proxy['/og'].rewrite('/og/problems/test.png?lang=zh'), '/api/v1/og/problems/test.png?lang=zh')
    }
  } finally {
    if (previous === undefined) delete process.env.PORT
    else process.env.PORT = previous
  }
})
