(() => {
  // Both the page and the dedicated worker run the same decoder. Report
  // worker times in the page's time domain before crossing the message port.
  function stream(canvas, endpoint, origin, check, report, fail) {
    const offset = performance.timeOrigin - origin;
    const now = () => performance.now() + offset;
    const ctx = canvas.getContext('2d', {alpha: false});
    const socket = new WebSocket(endpoint);
    socket.binaryType = 'arraybuffer';
    socket.onmessage = e => present(e.data).catch(error => {
      socket.close();
      fail(error.message);
    });
    socket.onclose = () => fail('Frame stream closed');

    function paint(image, timing, bytes, received, decoded, codec='deflate') {
      ctx.putImageData(image, 0, 0);
      const drawn = now();
      socket.send('ack');
      const [seq, id, ingress, hid, sampled, encoded, sent] = timing;
      const frame = {seq, id, bytes, codec, ingress, hid, sampled, encoded, sent,
        received, decoded, drawn};
      if (check) frame.pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
      report(frame);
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
      const received = now();
      const timing = new Float64Array(packet, 0, 7);
      const payload = new Uint8Array(packet, timing.byteLength);
      if (new DataView(packet).getUint32(timing.byteLength, true) === 0x31454c52) {
        unpack(new Uint32Array(packet, timing.byteLength));
        paint(image, timing, payload.length, received, now(), 'runs');
        return;
      }
      const stream = new Blob([payload]).stream().pipeThrough(new DecompressionStream('deflate'));
      const rgba = new Uint8ClampedArray(await new Response(stream).arrayBuffer());
      const decoded = now();
      paint(new ImageData(rgba, canvas.width, canvas.height), timing, payload.length, received, decoded);
    }

    return line => {
      if (socket.readyState === WebSocket.OPEN) socket.send(line);
    };
  }

  if (typeof document === 'undefined') {
    self.onmessage = ({data: {canvas, endpoint, origin, check}}) => {
      const transmit = stream(canvas, endpoint, origin, check,
        frame => self.postMessage(frame, frame.pixels ? [frame.pixels.buffer] : []),
        error => self.postMessage({error}));
      self.onmessage = e => transmit(e.data);
    };
    return;
  }

  const options = new URLSearchParams(location.search);
  const standalone = document.body.dataset.standalone;
  const check = options.has('check');
  // The comparison runner can turn individual optimizations off. Interactive
  // sessions use both by default, with pointermove on unsupported browsers.
  const combined = !baseline && !['main','worker','raw','defer'].some(k => options.has(k));
  const raw = (combined || options.has('raw')) && isSecureContext && 'onpointerrawupdate' in window;
  const deferLabels = combined || options.has('defer');

  // A preview owns its socket, decoder, contact and acknowledgement queue.
  // The two platforms share only the layout and scale controls.
  function preview(platform) {
    const card = document.getElementById('preview').content.firstElementChild.cloneNode(true);
    card.dataset.platform = platform;
    const name = platform === 'ios' ? 'iOS' : 'Android';
    card.setAttribute('aria-label', name + ' preview');
    const el = field => card.querySelector('[data-field="' + field + '"]');
    if (standalone) {
      for (const node of card.querySelectorAll('[data-field]')) node.id = node.dataset.field;
      el('reset').hidden = platform === 'ios';
    }
    const canvas = el('screen');
    canvas.setAttribute('aria-label', name + ' position pad');
    el('name').textContent = name;
    el('reset').setAttribute('aria-label', 'Reset ' + name);
    document.querySelector('.previews').append(card);

    function state(value) {
      card.dataset.state = value;
      el('status').textContent = value;
      el('reset').disabled = value !== 'Live';
      card.querySelector('.placeholder').textContent = {
        Starting: 'Waiting for ' + name + '…',
        Unavailable: name + ' is not running.',
        Disconnected: 'Connection lost. Reload to reconnect.',
      }[value] ?? '';
    }
    state('Starting');
    let labelTimer;
    let active = null, last, frames = 0, pending = [], busy = false, stopped = false;
    let serial = 0, transmit;

    function fail(error) {
      if (stopped) return;
      stopped = true;
      end();
      state('Disconnected');
      console.error(error);
    }

    function labels({phase, x, y}) {
      el('xy').textContent = x.toFixed(2) + ', ' + y.toFixed(2);
      el('phase').textContent = ['Pressed', 'Dragging', 'Released'][phase];
    }

    function refreshLabels() {
      clearTimeout(labelTimer);
      labelTimer = undefined;
      labels(last);
    }

    function report(frame) {
      if (frame.error) return fail(frame.error);
      frame.reported = performance.now();
      if (stopped) return;
      if (!frames) state('Live');
      el('frames').textContent = String(++frames);
      if (labelTimer !== undefined) refreshLabels();
      canvas.dispatchEvent(new CustomEvent('whit-frame', {detail: frame}));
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
      last = {phase, x, y, at, id: ++serial,
        sourceAt: event?.timeStamp ?? null, kind: event?.type ?? null};
      if (baseline) {
        if (phase === 1 && pending.at(-1)?.phase === 1) pending.pop();
        pending.push(last);
        flush().catch(fail);
      } else {
        transmit([phase, x, y, serial].join(' '));
      }
      // Avoid scheduling an unrelated DOM paint in the input handler. A
      // non-changing component still needs a coordinate readout.
      if (!deferLabels) labels(last);
      else labelTimer ??= setTimeout(refreshLabels, 120);
      canvas.dispatchEvent(new CustomEvent('whit-input', {detail: last}));
    }

    function end(event) {
      if (active === null || (event && active !== event.pointerId)) return;
      const id = active;
      active = null;
      if (!stopped) send(2, event);
      if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
    }

    canvas.addEventListener('pointerdown', event => {
      if (!frames || stopped || active !== null || event.button !== 0) return;
      event.preventDefault();
      canvas.setPointerCapture(event.pointerId);
      active = event.pointerId;
      send(0, event);
    });
    canvas.addEventListener(raw ? 'pointerrawupdate' : 'pointermove', event => {
      if (stopped || event.pointerId !== active) return;
      if (raw && !canvas.hasPointerCapture(active)) return end();
      send(1, event);
    });
    canvas.addEventListener('pointerup', end);
    for (const type of ['lostpointercapture', 'pointercancel']) {
      canvas.addEventListener(type, event => { if (event.pointerId === active) end(); });
    }
    for (const type of ['pagehide', 'blur']) window.addEventListener(type, () => end());
    document.addEventListener('visibilitychange', () => { if (document.hidden) end(); });
    el('reset')?.addEventListener('click', () => {
      if (active !== null || stopped || !transmit) return;
      clearTimeout(labelTimer);
      labelTimer = undefined;
      transmit('reset');
      el('xy').textContent = '—';
      el('phase').textContent = 'Ready';
    });
    async function poll() {
      const ctx = canvas.getContext('2d', {alpha: false});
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
        ctx.putImageData(image, 0, 0);
        report({seq, id: timing[1], ingress: timing[2], hid: timing[3], sampled: timing[4],
          encoded: timing[5], sent: timing[6], bytes, codec: 'deflate', received, decoded,
          drawn: performance.now()});
      }
    }

    function connect(endpoint) {
      if (baseline) {
        poll().catch(fail);
      } else if (options.has('worker') && canvas.transferControlToOffscreen && window.Worker) {
        const worker = new Worker('app.js');
        const target = canvas.transferControlToOffscreen();
        worker.onmessage = e => report(e.data);
        worker.onerror = e => fail(e.message);
        worker.postMessage({canvas: target, endpoint, origin: performance.timeOrigin, check}, [target]);
        transmit = line => worker.postMessage(line);
        canvas.dataset.worker = 'true';
      } else {
        transmit = stream(canvas, endpoint, performance.timeOrigin, check, report, fail);
      }
      canvas.dataset.raw = String(raw);
    }
    return {connect, end, unavailable: () => state('Unavailable')};
  }

  const platforms = standalone ? [standalone] : ['ios', 'android'];
  const previews = new Map(platforms.map(key => [key, preview(key)]));
  const scales = document.querySelectorAll('.scale button');
  for (const scale of scales) {
    scale.addEventListener('click', () => {
      if (scale.getAttribute('aria-pressed') === 'true') return;
      for (const pad of previews.values()) pad.end();
      for (const option of scales) option.setAttribute('aria-pressed', String(option === scale));
    });
  }

  async function start() {
    if (standalone) {
      document.getElementById('guide').textContent = 'Drag anywhere on the pad to move its marker.';
      const url = new URL('live', location.href);
      url.protocol = 'ws:';
      previews.get(standalone).connect(url.href);
      return;
    }
    const waiting = new Map(previews);
    while (waiting.size) {
      let sessions;
      try {
        const response = await fetch('sessions');
        if (!response.ok) throw Error('Session unavailable');
        sessions = await response.json();
      } catch {
        for (const pad of waiting.values()) pad.unavailable();
        return;
      }
      for (const [key, pad] of waiting) {
        if (sessions[key] === null) continue;
        if (sessions[key]) pad.connect(sessions[key]);
        else pad.unavailable();
        waiting.delete(key);
      }
      if (waiting.size) await new Promise(resolve => setTimeout(resolve, 250));
    }
  }
  start();
})();
