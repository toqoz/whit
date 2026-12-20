// Optional comparator only. Same UIKit fixture, no device control by the native host.
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { appendFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { createInterface } from 'node:readline'
import { setTimeout as sleep } from 'node:timers/promises'

const [tmp, udid] = process.argv.slice(2)
const require = createRequire(tmp + '/package.json')
const WebSocket = require('ws')
const sharp = require('sharp')
const cli = spawn(tmp + '/node_modules/.bin/serve-sim',
  ['--quiet','--no-preview','--device-set', tmp + '/devices', udid],
  {stdio: ['ignore','pipe','inherit']})
const stop = setTimeout(() => {
  console.error('serve-sim test timeout')
  cli.kill()
  process.exit(1)
}, 90000)
const frames = []
let socket
let stream
let acks = 0
const running = new AbortController()

// Split by part length so a network chunk boundary cannot lose a frame.
async function collect(url) {
  const response = await fetch(url, {signal: running.signal})
  if (!response.ok) throw Error('MJPEG ' + response.status)
  let buffer = Buffer.alloc(0)
  for await (const data of response.body) {
    buffer = Buffer.concat([buffer, data])
    for (;;) {
      const end = buffer.indexOf('\r\n\r\n')
      if (end === -1) break
      const header = buffer.subarray(0, end).toString()
      const n = Number(/Content-Length:\s*(\d+)/i.exec(header)?.[1])
      if (!Number.isInteger(n) || n < 1 || n > 20_000_000) throw Error(header.slice(0,200))
      const size = end + 4 + n
      if (buffer.length < size) break
      frames.push(buffer.subarray(end+4,size))
      buffer = buffer.subarray(size)
      if (frames.length >= 750) throw Error('stream exceeded sample limit')
    }
  }
}

function send(type, x, y, ack) {
  const event = Buffer.from(JSON.stringify({type, x, y, ack}))
  socket.send(Buffer.concat([Buffer.from([3]), event]))
}

try {
  let state
  for await (const line of createInterface({ input: cli.stdout })) {
    if (line.startsWith('{')) { state = JSON.parse(line); break }
  }
  if (state?.device !== udid) throw Error('No matching device in serve-sim output')
  for (const url of [state.streamUrl,state.wsUrl]) {
    if (new URL(url).hostname !== '127.0.0.1') throw Error('Expected local connection')
  }
  stream = collect(state.streamUrl).catch(e => {
    if (!running.signal.aborted) { console.error(e); process.exitCode = 1 }
  })
  socket = new WebSocket(state.wsUrl)
  socket.on('message', data => {
    if (data[0] !== 0x84) return
    const ack = JSON.parse(data.subarray(1))
    if (ack.ok) acks++
    else console.error('HID refused',ack)
  })
  await once(socket,'open')
  for (let i=0;i<150 && !frames.length;i++) await sleep(100)
  if (!frames.length) throw Error('No MJPEG data')
  await sleep(2200)
  // Leave the app on screen while one pointer traces all three legs.
  const path = [[.2,.4],[.8,.4],[.3,.6],[.7,.6]]
  let seq = 0
  send('begin', ...path[0], ++seq)
  for (let k=1;k<path.length;k++) {
    await sleep(350)
    const [x,y] = path[k-1], [u,v] = path[k]
    for (let step=1;step<=20;step++) {
      send('move', x+(u-x)*step/20, y+(v-y)*step/20, ++seq)
      await sleep(40)
    }
  }
  await sleep(350)
  send('end', ...path[3], ++seq)
  await sleep(1000)
} finally {
  socket?.terminate()
  running.abort()
  cli.kill()
  clearTimeout(stop)
}
await stream
console.log('serve-sim responses',acks,'/62, MJPEG images',frames.length)
writeFileSync('frames.csv','')
let last
for (const frame of frames) {
  const rgb = await sharp(frame).resize(200,400,{fit:'fill'}).removeAlpha().raw().toBuffer()
  const stats = [[0,0,0],[0,0,0],[0,0,0]]
  for (let y=140;y<260;y++) for (let x=0;x<200;x++) {
    const start=(200*y+x)*3
    for (let c=0;c<3;c++) if (rgb[start+c]>175 && rgb[start+(c+1)%3]<90 && rgb[start+(c+2)%3]<90) {
      stats[c][0]++
      stats[c][1]+=x
      stats[c][2]+=y
    }
  }
  const c=stats.findIndex(([n]) => n>=80 && n<=500)
  if (c<0) continue
  const [n,sx,sy]=stats[c]
  const mark=['RGB'[c],(sx/n+.5)/200,(sy/n+.5)/400]
  if (last && last[0]===mark[0] && Math.abs(last[1]-mark[1])<.003 && Math.abs(last[2]-mark[2])<.003) continue
  appendFileSync('frames.csv',mark.join(',')+'\n')
  if (last?.[0]!==mark[0]) writeFileSync(mark[0]+'.jpg',frame)
  last=mark
}
