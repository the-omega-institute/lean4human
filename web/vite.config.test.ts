import assert from 'node:assert/strict'
import { once } from 'node:events'
import { createServer, get, request } from 'node:http'
import test from 'node:test'
import { apiProxy } from './vite.config.ts'

test('rotate per connection, skip a stopped replica, then use it after recovery', async t => {
  const servers = [0, 1, 2].map(i => createServer((_, res) => res.end(String(i))))
  t.after(() => servers.forEach(server => server.close()))
  const ports = await Promise.all(servers.map(async server => {
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    return server.address().port
  }))
  const { ws, target, agent } = apiProxy(ports)
  assert.equal(ws, true)
  const read = () => new Promise((resolve, reject) => {
    get(target, { agent }, res => {
      let body = ''
      res.on('data', chunk => body += chunk)
      res.on('end', () => resolve(body))
    }).on('error', reject)
  })
  assert.deepEqual(await Promise.all([read(), read(), read()]), ['0', '1', '2'])
  servers[0].close()
  await once(servers[0], 'close')
  assert.equal(await read(), '1')
  servers[0].listen(ports[0], '127.0.0.1')
  await once(servers[0], 'listening')
  assert.deepEqual(await Promise.all([read(), read(), read()]), ['1', '2', '0'])
  await Promise.all(servers.map(server => new Promise(resolve => server.close(resolve))))
  await assert.rejects(read(), { code: 'ECONNREFUSED' })
})

test('a WebSocket upgrade skips a refused connection before forwarding headers', { timeout: 5000 }, async t => {
  const offline = createServer()
  const replica = createServer()
  t.after(() => { offline.close(); replica.close() })
  for (const server of [offline, replica]) {
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
  }
  const { target, agent } = apiProxy([offline.address().port, replica.address().port])
  offline.close()
  await once(offline, 'close')
  replica.once('upgrade', (req, socket) => {
    assert.equal(req.url, '/api/v1/problems/hot/live?locale=zh')
    assert.equal(req.headers.upgrade, 'websocket')
    socket.end('HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n')
  })
  const upgrade = get(target + '/api/v1/problems/hot/live?locale=zh', {
    agent, headers: { Connection: 'Upgrade', Upgrade: 'websocket' },
  })
  const [response, socket] = await once(upgrade, 'upgrade')
  socket.destroy()
  assert.equal(response.statusCode, 101)
})

test('a write accepted before the connection breaks is never replayed on another replica', { timeout: 5000 }, async t => {
  const deliveries: number[] = []
  const servers = [0, 1, 2].map(index => createServer((req, res) => {
    req.resume()
    req.on('end', () => {
      deliveries.push(index)
      if (index === 0) req.socket.destroy()
      else res.end()
    })
  }))
  t.after(() => servers.forEach(server => server.close()))
  const ports = await Promise.all(servers.map(async server => {
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    return server.address().port
  }))
  const { target, agent } = apiProxy(ports)
  const write = request(target, { agent, method: 'POST' })
  const reply = once(write, 'response')
  write.end('vote')
  await assert.rejects(reply, { code: 'ECONNRESET' })
  assert.deepEqual(deliveries, [0])
})
