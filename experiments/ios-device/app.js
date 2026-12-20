(() => {
  const el = id => document.getElementById(id);
  const canvas = el('screen');
  const ctx = canvas.getContext('2d', {alpha: false});
  const size = el('size');
  let active = null, last, frames = 0, pending = [], busy = false, stopped = false;

  let serial = 0, socket;

  function fail(error) {
    if (stopped) return;
    socket?.close();
    stopped = true;
    el('status').textContent = 'Disconnected';
    console.error(error);
  }

  // Serialize requests so a release cannot overtake a move. Only consecutive,
  // unsent move samples may replace one another.
  async function flush() {
    if (busy) return;
    busy = true;
    try {
      while (pending.length) {
        const {phase, x, y, id} = pending.shift();
        const res = await fetch('input', {
          method: 'POST', keepalive: phase === 2,
          headers: {'X-Touch': [phase, x, y, id].join(' ')},
        });
        if (!res.ok) throw Error('Input ' + res.status);
      }
    } finally {
      busy = false;
    }
  }

  function send(phase, event) {
    const at = performance.now();
    const rect = canvas.getBoundingClientRect();
    const clamp = n => Math.min(1, Math.max(0, n));
    const x = event ? clamp((event.clientX - rect.left) / rect.width) : last.x;
    const y = event ? clamp((event.clientY - rect.top) / rect.height) : last.y;
    if (phase === 1 && x === last.x && y === last.y) return;
    last = {phase, x, y, at, id: ++serial};
    if (baseline) {
      if (phase === 1 && pending.at(-1)?.phase === 1) pending.pop();
      pending.push(last);
      flush().catch(fail);
    } else if (socket.readyState === WebSocket.OPEN) {
      socket.send([phase, x, y, serial].join(' '));
    }
    el('xy').textContent = x.toFixed(2) + ', ' + y.toFixed(2);
    el('phase').textContent = ['Pressed', 'Dragging', 'Released'][phase];
    canvas.dispatchEvent(new CustomEvent('whit-input', {detail: last}));
  }

  function end(event) {
    if (active === null || (event && active !== event.pointerId)) return;
    const id = active;
    active = null;
    send(2, event);
    if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
  }

  canvas.addEventListener('pointerdown', event => {
    if (!frames || stopped || active !== null || event.button !== 0) return;
    event.preventDefault();
    canvas.setPointerCapture(event.pointerId);
    active = event.pointerId;
    send(0, event);
  });
  canvas.addEventListener('pointermove', event => {
    if (event.pointerId === active) send(1, event);
  });
  canvas.addEventListener('pointerup', end);
  for (const type of ['lostpointercapture', 'pointercancel']) {
    canvas.addEventListener(type, event => { if (event.pointerId === active) end(); });
  }
  for (const type of ['pagehide', 'blur']) window.addEventListener(type, () => end());
  document.addEventListener('visibilitychange', () => { if (document.hidden) end(); });
  size.addEventListener('click', () => {
    end();
    size.setAttribute('aria-pressed', String(size.getAttribute('aria-pressed') !== 'true'));
  });

  function paint(image, timing, bytes, received, decoded, codec='deflate') {
    ctx.putImageData(image, 0, 0);
    const drawn = performance.now();
    if (socket) socket.send('ack');
    if (!frames) el('status').textContent = 'Live';
    el('frames').textContent = String(++frames);
    const [seq, id, ingress, hid, sampled, encoded, sent] = timing;
    canvas.dispatchEvent(new CustomEvent('whit-frame', {detail: {
      seq, id, bytes, codec, ingress, hid, sampled, encoded, sent, received, decoded, drawn,
    }}));
  }

  async function poll() {
    let seq = 0;
    while (!stopped) {
      const res = await fetch('frame?' + seq);
      const received = performance.now();
      if (res.status === 204) continue;
      if (!res.ok) throw Error('Frame ' + res.status);
      const timing = res.headers.get('X-Timing').split(',').map(Number);
      seq = timing[0];
      const bytes = Number(res.headers.get('Content-Length'));
      const rgba = new Uint8ClampedArray(await res.arrayBuffer());
      const decoded = performance.now();
      const image = new ImageData(rgba, canvas.width, canvas.height);
      await new Promise(resolve => requestAnimationFrame(resolve));
      paint(image, timing, bytes, received, decoded);
    }
  }

  // Reuse a single image for flat-color frames. Every packet paints the
  // entire component, including when a previous frame was skipped.
  const image = new ImageData(canvas.width, canvas.height);
  const pixels = new Uint32Array(image.data.buffer);
  function unpack(words) {
    if (words.length % 2 !== 1) throw Error('Incomplete pixel run');
    let offset = 0;
    for (let i = 1; i < words.length; i += 2) {
      const end = offset + words[i];
      if (end <= offset || end > pixels.length) throw Error('Invalid pixel run');
      pixels.fill(words[i + 1], offset, end);
      offset = end;
    }
    if (offset !== pixels.length) throw Error('Truncated frame');
  }

  async function present(packet) {
    const received = performance.now();
    const timing = new Float64Array(packet, 0, 7);
    const payload = new Uint8Array(packet, timing.byteLength);
    if (new DataView(packet).getUint32(timing.byteLength, true) === 0x31454c52) {
      unpack(new Uint32Array(packet, timing.byteLength));
      paint(image, timing, payload.length, received, performance.now(), 'runs');
      return;
    }
    const stream = new Blob([payload]).stream().pipeThrough(new DecompressionStream('deflate'));
    const rgba = new Uint8ClampedArray(await new Response(stream).arrayBuffer());
    const decoded = performance.now();
    paint(new ImageData(rgba, canvas.width, canvas.height), timing, payload.length, received, decoded);
  }

  if (baseline) {
    poll().catch(fail);
  } else {
    const url = new URL('live', location.href);
    url.protocol = 'ws:';
    socket = new WebSocket(url);
    socket.binaryType = 'arraybuffer';
    socket.onmessage = e => present(e.data).catch(fail);
    socket.onclose = () => fail(Error('Frame stream closed'));
  }
})();
