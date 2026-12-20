// A visible text marker painted alongside a verified canvas update supplies
// Chromium presentation feedback. Only the independent watcher sees window pixels.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {existsSync, readFileSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {setTimeout as sleep} from 'node:timers/promises';

const [tmp, out, mode] = process.argv.slice(2);
const plain = mode === 'plain';
const {chromium} = createRequire(tmp + '/package.json')('playwright-core');
const url = readFileSync(tmp + '/url', 'utf8').trim() + (plain ? '' : '?check');
const [header, ...lines] = readFileSync(new URL('./gesture.csv', import.meta.url), 'utf8').trim().split(/\r?\n/);
assert.equal(header, 'phase,x,y');
const gesture = lines.map(line => {
  const [phase,x,y] = line.split(',').map(Number);
  assert([0,1,2].includes(phase) && x >= 0 && x < 320 && y >= 0 && y < 192, line);
  return {phase,x,y};
});

function observe(plain) {
  const trace = window.probe = {
    rows: [], timeOrigin: performance.timeOrigin, isolated: crossOriginIsolated,
    plain, elementTiming: !plain && PerformanceObserver.supportedEntryTypes.includes('element'),
  };
  if (trace.elementTiming) {
    new PerformanceObserver(list => {
      for (const e of list.getEntries()) {
        if (!e.identifier.startsWith('whit-')) continue;
        const row = trace.rows[Number(e.identifier.slice(5)) - 1];
        row.paintTime = e.paintTime ?? null;
        row.renderTime = e.renderTime ?? null;
        row.presented = e.presentationTime > 0 && e.presentationTime >= row.drawn ? e.presentationTime : null;
        row.observed = performance.now();
      }
    }).observe({type:'element', buffered:true});
  }

  window.addEventListener('whit-input', e => {
    trace.rows.push({...e.detail, presented:null, paintTime:null, renderTime:null});
  }, true);
  window.addEventListener('whit-frame', e => {
    const {pixels:readback, ...frame} = e.detail;
    const canvas = e.target;
    trace.lastFrame = frame.seq;
    const row = trace.rows.at(-1);
    if (row && (row.id !== frame.id || row.drawn !== undefined)) return;
    // Normal page. Keep only the input watermark and rely on the independent
    // window observer to identify the first frame containing the new pixels.
    if (plain) {
      if (!row) trace.ready = true;
      else if (!row.hid) Object.assign(row, {hid:frame.hid, ingress:frame.ingress,
        sent:frame.sent, received:frame.received});
      return;
    }
    const pixels = readback ?? canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data;
    if (!row) trace.blue = Array.from(pixels.slice(4*(96*3*canvas.width+480),4*(96*3*canvas.width+480)+4));
    const x = row ? Math.max(10, Math.min(310, row.x * 320)) : 160;
    const y = row ? Math.max(10, Math.min(182, row.y * 192)) : 96;
    const color = !row ? [101,159,255] : row.phase === 2 ? [255,146,92] : [69,240,175];
    // Check the center and four points just inside the UIKit dot's 9 pt radius.
    // A stale dot near the new target can cover the center alone.
    const points = [[0,0],[5,0],[-5,0],[0,5],[0,-5]];
    for (const [dx,dy] of points) {
      const offset = 4 * (Math.floor((y+dy)*3) * canvas.width + Math.floor((x+dx)*3));
      if (!color.every((v,i) => Math.abs(pixels[offset+i] - v) < 20)) return;
    }
    if (!row) {
      trace.ready = true;
      return;
    }
    Object.assign(row, frame, {checked:performance.now()});
    // Element Timing measures first text paint, so each ID needs a new block.
    const marker = document.createElement('div');
    marker.setAttribute('elementtiming', 'whit-' + row.id);
    marker.style.cssText = 'position:fixed;top:24px;left:45%;font:16px monospace;pointer-events:none';
    marker.textContent = 'Frame ' + row.id;
    if (window.marker) window.marker.replaceWith(marker);
    else document.body.append(marker);
    window.marker = marker;
  }, true);
}

const result = {rows:[], watch:{ready:false}};
async function watchWindow(pid) {
  if (!pid || !existsSync(tmp + '/watch')) {
    result.watch.error = pid ? 'No watcher' : 'No browser PID';
    return;
  }
  const child = spawn(tmp + '/watch', ['web', String(pid)], {cwd:out, stdio:['pipe','pipe','inherit']});
  const closed = new Promise(resolve => child.once('close', (code,signal) => {
    Object.assign(result.watch, {code,signal});
    resolve(true);
  }));
  child.once('error', e => {result.watch.error = e.message;});
  child.stdin.on('error', e => {result.watch.error = e.message;});
  const ready = new Promise(resolve => {
    let log = '';
    child.stdout.setEncoding('utf8').on('data', chunk => {
      log += chunk;
      if (/^ready\r?$/m.test(log)) resolve(true);
    });
  });
  result.watch.ready = await Promise.race([ready, closed.then(()=>false), sleep(14000,false,{ref:false})]);
  if (!result.watch.ready) result.watch.error ??= 'No ready signal';
  return async () => {
    child.stdin.end();
    if (!await Promise.race([closed, sleep(5000,false,{ref:false})])) {
      result.watch.error = 'Watcher did not exit';
      child.kill('SIGKILL');
      await closed;
    }
  };
}

const browser = await chromium.launch({channel:'chrome', headless:false,
  args:['--window-position=10,38','--window-size=800,680']});
let page, stop;
try {
  result.chrome = browser.version();
  const cdp = await browser.newBrowserCDPSession();
  const info = await cdp.send('SystemInfo.getProcessInfo').catch(() => null);
  result.pid = info?.processInfo.find(p => p.type === 'browser')?.id ?? null;
  await cdp.detach();
  const context = await browser.newContext({viewport:{width:800,height:580}, deviceScaleFactor:1});
  // Keep the catalog's normal response headers, including for diagnostics.
  // Presentation timestamps on a non-isolated document may be rounded.
  page = await context.newPage();
  page.on('pageerror', error => console.error(error.message));
  page.on('console', msg => { if (msg.type() === 'error') console.error(msg.text().replaceAll(url.split('?')[0], '[session]')); });
  await page.addInitScript(observe, plain);
  await page.goto(url, {waitUntil:'domcontentloaded'});
  await page.bringToFront();
  await page.waitForFunction(() => window.probe.ready && document.visibilityState === 'visible',
    null, {timeout:45000,polling:100});
  result.title = await page.title();
  result.focus = await page.evaluate(() => document.hasFocus());
  const rect = result.rect = await page.locator('#screen').boundingBox();
  assert(rect.width === 320 && rect.height === 192 && rect.x >= 0 && rect.y >= 0 &&
    rect.x + rect.width <= 800 && rect.y + rect.height <= 580, JSON.stringify(rect));
  console.log('Chrome', result.chrome, result.pid, result.title);
  stop = await watchWindow(result.pid);
  if (plain) assert(result.watch.ready, 'The plain page requires the window observer');
  for (const [i,{phase,x,y}] of gesture.entries()) {
    if (phase !== 2) await page.mouse.move(rect.x + x, rect.y + y);
    if (phase === 0) await page.mouse.down();
    if (phase === 2) await page.mouse.up();
    if (plain) {
      // No extra DOM, canvas readback, page polling or per-event CDP query.
      await sleep(i === 0 ? 850 : 200);
      // A loaded VM can take more than one interval. Hold the contact
      // without any further page queries until the window catches up.
      for (let attempt = 0; attempt < 80; ++attempt) {
        const seen = readFileSync(out+'/watch.csv','utf8').trim().split('\n').at(-1).split(',');
        if (seen[2] === (phase === 2 ? 'R' : 'G') &&
            Math.abs(Number(seen[3])-x)<2 && Math.abs(Number(seen[4])-y)<2) break;
        await sleep(25);
      }
      continue;
    }
    await page.waitForFunction(i => {
      const {rows, elementTiming} = window.probe, row = rows[i];
      return row?.drawn !== undefined &&
        (!elementTiming || row.observed !== undefined || performance.now() - row.checked > 400);
    }, i, {timeout:12000,polling:20});
    const row = await page.evaluate(i => window.probe.rows[i], i);
    assert.equal(row.id, i+1);
    assert.equal(row.phase, phase);
    assert(Math.abs(row.x*320-x) < 1.1 && Math.abs(row.y*192-y) < 1.1, JSON.stringify(row));
    assert(row.sourceAt !== null && row.sourceAt <= row.at + .2 && row.at <= row.drawn + .2);
    await sleep(80);
  }
  await sleep(350);
  // Verify the released marker in a compositor screenshot, outside the timed path.
  const png = await page.screenshot({path:out+'/web.png'});
  const last = gesture.at(-1);
  assert.equal(last.phase, 2);
  result.released = await page.evaluate(async ({png,rect,last}) => {
    // Decode in memory. The bridge CSP deliberately disallows data: image URLs.
    const bytes = Uint8Array.from(atob(png), c => c.charCodeAt(0));
    const image = await createImageBitmap(new Blob([bytes], {type:'image/png'}));
    const ctx = document.createElement('canvas').getContext('2d');
    const x = Math.round(rect.x + Math.max(10, Math.min(310, last.x)));
    const y = Math.round(rect.y + Math.max(10, Math.min(182, last.y)));
    ctx.drawImage(image, x,y,1,1,0,0,1,1);
    image.close();
    return Array.from(ctx.getImageData(0,0,1,1).data);
  }, {png:png.toString('base64'),rect,last});
  assert([255,146,92].every((v,i) => Math.abs(result.released[i]-v)<20), 'Missing release in web.png');
  assert.equal(await page.evaluate(() => window.probe.rows.length), gesture.length);
} catch (e) {
  result.error = e.message;
  if (page) {
    result.diagnostic = await page.evaluate(() => [document.visibilityState, document.hasFocus(),
      document.title, document.querySelector('#status')?.innerText, window.probe?.lastFrame, window.probe?.blue]).catch(()=>null);
    console.warn('Window diagnostic',result.diagnostic);
  }
  throw e;
} finally {
  if (stop) await stop();
  if (page) Object.assign(result, await page.evaluate(() => window.probe).catch(()=>null));
  const count = result.rows.filter(r=>r.presented !== null).length;
  if (plain) console.log('Plain page', result.rows.length, 'inputs', result.watch);
  else {
    console.log('Element presentations', count, '/', gesture.length, 'isolated', result.isolated, result.watch);
    if (count !== gesture.length) console.warn('Missing Element Timing samples remain null in web.json');
  }
  writeFileSync(out+'/web.json', JSON.stringify(result,null,2));
  await browser.close();
}
