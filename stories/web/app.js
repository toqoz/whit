(() => {
  function stream(canvas, endpoint, report, fail) {
    const now = () => performance.now();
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
      report({seq, id, bytes, codec, ingress, hid, sampled, encoded, sent,
        received, decoded, drawn});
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

  // Chrome delivers raw samples ahead of the next frame. Other browsers use
  // ordinary pointer movement.
  const movement = isSecureContext && 'onpointerrawupdate' in window
    ? 'pointerrawupdate' : 'pointermove';

  // Both apps start on the pad and list it only in the sample.
  const PAD = 'position-pad';

  // The stage from the style of the page, at three pixels per point.
  const style = getComputedStyle(document.body);
  const [stageWidth, stageHeight] = ['--stage-width', '--stage-height'].map(name => Number(style.getPropertyValue(name)));
  const SCALE = 3;
  document.querySelector('.spec').textContent = `${stageWidth} × ${stageHeight} · @${SCALE}×`;

  // A preview owns its socket, decoder, contact and acknowledgement queue.
  // The two platforms share the layout, scale and selected story.
  function preview(platform) {
    const card = document.getElementById('preview').content.firstElementChild.cloneNode(true);
    card.dataset.platform = platform;
    const name = platform === 'ios' ? 'iOS' : 'Android';
    card.setAttribute('aria-label', name + ' preview');
    const el = field => card.querySelector('[data-field="' + field + '"]');
    const canvas = el('screen');
    canvas.width = stageWidth * SCALE;
    canvas.height = stageHeight * SCALE;
    el('name').textContent = name;
    el('reset').setAttribute('aria-label', 'Reset ' + name);
    document.querySelector('.previews').append(card);

    let stories = new Map();
    let selected = {id: PAD, title: 'component'};

    function state(value) {
      card.dataset.state = value;
      el('status').textContent = value;
      const missing = value === 'Live' && !stories.has(selected.id);
      card.toggleAttribute('data-missing', missing);
      el('reset').disabled = value !== 'Live' || missing;
      card.querySelector('.placeholder').textContent = missing
        ? 'No ' + selected.title + ' story on ' + name + '.'
        : {
          Starting: 'Waiting for ' + name + '…',
          Unavailable: name + ' is not running.',
          Disconnected: 'Connection lost. Reload to reconnect.',
        }[value] ?? '';
    }

    function clear() {
      clearTimeout(labelTimer);
      labelTimer = undefined;
      el('xy').textContent = '—';
      el('phase').textContent = 'Ready';
    }

    function show(story) {
      end();
      const changed = story.id !== selected.id;
      selected = story;
      canvas.setAttribute('aria-label', name + ' ' + story.title);
      el('framework').textContent = stories.get(story.id)?.framework ?? '';
      state(card.dataset.state ?? 'Starting');
      if (changed) clear();
      sync();
    }

    // The app ignores a request for the story it already shows, and the
    // launcher sends its last frame again. A page that reconnects can
    // therefore always ask, without resetting the component.
    function sync() {
      if (frames && !stopped && stories.has(selected.id)) transmit('story ' + selected.id);
    }
    let labelTimer;
    let active = null, last, frames = 0, stopped = false;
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
      frame.reported = performance.now();
      if (stopped) return;
      const first = !frames;
      el('frames').textContent = String(++frames);
      if (first) sync();
      // Outside the sample the pad only proves that the app runs. Wait for
      // the component before showing anything.
      const waiting = first && !stories.has(PAD) && stories.has(selected.id);
      if (card.dataset.state === 'Starting' && !waiting) state('Live');
      if (labelTimer !== undefined) refreshLabels();
      canvas.dispatchEvent(new CustomEvent('whit-frame', {detail: frame}));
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
      transmit([phase, x, y, serial].join(' '));
      // Avoid scheduling an unrelated DOM paint in the input handler. A
      // non-changing component still needs a coordinate readout.
      labelTimer ??= setTimeout(refreshLabels, 120);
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
    canvas.addEventListener(movement, event => {
      if (stopped || event.pointerId !== active) return;
      if (!canvas.hasPointerCapture(active)) return end();
      send(1, event);
    });
    canvas.addEventListener('pointerup', end);
    for (const type of ['lostpointercapture', 'pointercancel']) {
      canvas.addEventListener(type, event => { if (event.pointerId === active) end(); });
    }
    for (const type of ['pagehide', 'blur']) window.addEventListener(type, () => end());
    document.addEventListener('visibilitychange', () => { if (document.hidden) end(); });
    el('reset').addEventListener('click', () => {
      if (active !== null || stopped || !transmit) return;
      transmit('reset');
      clear();
    });
    function connect(endpoint) {
      transmit = stream(canvas, endpoint, report, fail);
    }
    show(selected);
    return {
      connect, end, show,
      unavailable: () => state('Unavailable'),
      get stories() { return stories; },
      set stories(list) { stories = new Map((list ?? []).map(story => [story.id, story])); },
    };
  }

  const platforms = ['ios', 'android'];
  const previews = new Map(platforms.map(key => [key, preview(key)]));
  const scales = document.querySelectorAll('.scale button');
  for (const scale of scales) {
    scale.addEventListener('click', () => {
      if (scale.getAttribute('aria-pressed') === 'true') return;
      for (const pad of previews.values()) pad.end();
      for (const option of scales) option.setAttribute('aria-pressed', String(option === scale));
    });
  }

  // One list for both sides, in the order the apps declare their stories.
  // Stories of one component share a place in it and open its latest state.
  const nav = document.querySelector('nav');
  const states = document.querySelector('.states');
  const latest = new Map();
  let all = new Map();
  let current = PAD;
  const component = story => story.component ?? story.title;
  function button(text, id, pressed, open = () => id) {
    const element = document.createElement('button');
    element.type = 'button';
    element.dataset.story = id;
    element.textContent = text;
    element.setAttribute('aria-current', String(pressed));
    element.addEventListener('click', () => {
      history.replaceState(null, '', '#' + open());
      select(open());
    });
    return element;
  }

  function select(id) {
    const story = all.get(id);
    if (!story) return;
    const name = component(story);
    const title = story.component ? name + ' · ' + story.title : name;
    current = id;
    latest.set(name, id);
    document.querySelector('h1').textContent = name;
    document.title = title + ' · Whit Stories';
    document.getElementById('guide').textContent = id === PAD
      ? 'Drag on either pad to move its marker. Each platform keeps its own state.'
      : 'Use either component as you would on the device. Each platform keeps its own state.';
    for (const element of nav.children)
      element.setAttribute('aria-current', String(element.textContent === name));
    const same = [...all.values()].filter(other => component(other) === name);
    states.hidden = same.length < 2;
    states.replaceChildren(...same.map(other => button(other.title, other.id, other === story)));
    for (const pad of previews.values()) pad.show({id, title});
  }

  function list() {
    all = new Map([...previews.values()].flatMap(pad => [...pad.stories]));
    const first = new Map([...all.values()].reverse().map(story => [component(story), story.id]));
    const names = new Set([...all.values()].map(component));
    nav.replaceChildren(...[...names].map(name =>
      button(name, first.get(name), false, () => latest.get(name) ?? first.get(name))));
    nav.hidden = names.size < 2;
    // A bookmarked story can appear only once the second app has reported.
    select([location.hash.slice(1), current, ...all.keys()].find(id => all.has(id)));
  }

  async function start() {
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
      const ready = [...waiting].filter(([key]) => sessions[key] !== null);
      if (ready.some(([key]) => sessions[key])) {
        const stories = await fetch('stories').then(response => response.json()).catch(() => ({}));
        for (const [key, pad] of ready) pad.stories = stories[key];
        list();
      }
      for (const [key, pad] of ready) {
        if (sessions[key]) pad.connect(sessions[key]);
        else pad.unavailable();
        waiting.delete(key);
      }
      if (waiting.size) await new Promise(resolve => setTimeout(resolve, 250));
    }
  }
  start();
})();
