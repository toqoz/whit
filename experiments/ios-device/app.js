(() => {
  const el = id => document.getElementById(id);
  const canvas = el('screen');
  const ctx = canvas.getContext('2d', {alpha: false});
  const size = el('size');
  let active = null, last, frames = 0, pending = [], busy = false, stopped = false;

  function fail(error) {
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
        const {phase, x, y} = pending.shift();
        const res = await fetch('input', {
          method: 'POST', keepalive: phase === 2,
          headers: {'X-Touch': [phase, x, y].join(' ')},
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
    last = {phase, x, y, at};
    if (phase === 1 && pending.at(-1)?.phase === 1) pending.pop();
    pending.push(last);
    flush().catch(fail);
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

  async function display() {
    let seq = 0;
    while (!stopped) {
      const res = await fetch('frame?' + seq);
      if (res.status === 204) continue;
      if (!res.ok) throw Error('Frame ' + res.status);
      seq = Number(res.headers.get('X-Frame'));
      const bytes = Number(res.headers.get('Content-Length'));
      const rgba = new Uint8ClampedArray(await res.arrayBuffer());
      const image = new ImageData(rgba, canvas.width, canvas.height);
      await new Promise(resolve => requestAnimationFrame(resolve));
      ctx.putImageData(image, 0, 0);
      const drawn = performance.now();
      if (!frames) el('status').textContent = 'Live';
      el('frames').textContent = String(++frames);
      canvas.dispatchEvent(new CustomEvent('whit-frame', {detail: {seq, drawn, bytes}}));
    }
  }
  display().catch(fail);
})();
