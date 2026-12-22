// Hold the same bridge, UIKit process and Simulator open across all variants.
// This observer verifies both the writer's pixels and the page's canvas image.
import {createRequire} from 'node:module';
import {readFileSync, writeFileSync} from 'node:fs';
import assert from 'node:assert/strict';

const [tmp, out] = process.argv.slice(2);
const {chromium} = createRequire(tmp + '/package.json')('playwright-core');
const url = readFileSync(tmp + '/url','utf8').trim();
const results = [];

function observe() {
  const p = window.samples = {events: [], idle: [], ready: false};
  const probe = document.createElement('canvas');
  probe.width = probe.height = 1;
  const ctx = probe.getContext('2d', {willReadFrequently: true});

  window.addEventListener('whit-input', e => {
    p.events.push({...e.detail});
  }, true);
  window.addEventListener('whit-frame', e => {
    const {pixels, ...f} = e.detail;
    const canvas = e.target;
    if (!p.ready) {
      p.ready = true;
      p.worker = canvas.dataset.worker === 'true';
      p.raw = canvas.dataset.raw === 'true';
    }
    const input = p.events.at(-1);
    if (!input || input.id !== f.id || input.frame) return;
    const expected = input.phase === 2 ? [255,146,92] : [69,240,175];
    const matches = (a, offset=0) => expected.every((v,k) => Math.abs(a[offset + k] - v) < 20);
    const x = Math.floor(input.x * canvas.width), y = Math.floor(input.y * canvas.height);
    if (!matches(pixels, (y*canvas.width+x)*4)) return;
    input.frame = f;
    // A transferred canvas may still expose the previous bitmap on the page.
    // Read the DOM canvas at frame callbacks until the new pixel is observed.
    function check() {
      const start = performance.now();
      ctx.drawImage(canvas,x,y,1,1,0,0,1,1);
      if (matches(ctx.getImageData(0,0,1,1).data)) {
        input.tick = start;
        input.verified = performance.now();
      } else {
        input.misses = (input.misses || 0) + 1;
        requestAnimationFrame(check);
      }
    }
    requestAnimationFrame(check);
  }, true);
}

async function measure(browser, config, flags, round) {
  const page = await browser.newPage({viewport:{width:1280,height:840}, deviceScaleFactor:1});
  page.on('pageerror', error => console.error(error.message));
  page.on('console', msg => { if (msg.type() === 'error') console.error(msg.text()); });
  const row = {config, flags, round};
  results.push(row);
  try {
    await page.addInitScript(observe);
    await page.goto(url + '?check&' + flags, {waitUntil:'domcontentloaded'});
    await page.waitForFunction(() => window.samples.ready, null, {timeout:15000});
    await page.evaluate(() => new Promise(resolve => {
      function step(t) {
        window.samples.idle.push(t);
        if (window.samples.idle.length < 9) requestAnimationFrame(step);
        else resolve();
      }
      requestAnimationFrame(step);
    }));
    const r = await page.locator('#screen').boundingBox();
    let i = 0;
    async function wait(phase) {
      await page.waitForFunction(({i,phase}) => {
        const e = window.samples.events[i];
        return e?.phase === phase && e.verified !== undefined;
      },{i:i++,phase},{timeout:10000});
    }
    const move = (x,y) => page.mouse.move(r.x+x*r.width, r.y+y*r.height);
    for (let n=0; n<5; n++) {
      const y = .3 + n*.1;
      await move(.2, y);
      await page.mouse.down();
      await wait(0);
      await move(.43, y);
      await wait(1);
      await move(.8, y);
      await wait(1);
      await page.mouse.up();
      await wait(2);
    }
    const trace = await page.evaluate(()=>window.samples);
    assert.equal(trace.events.length,20);
    assert.equal(trace.worker,flags.includes('worker'));
    if (flags.includes('raw') || flags === 'combined') {
      assert(trace.raw);
      assert(trace.events.filter(e=>e.phase===1).every(e=>e.kind==='pointerrawupdate'));
    } else {
      assert(!trace.raw);
    }
    for (const e of trace.events) {
      assert(e.sourceAt <= e.at + .2 && e.at <= e.frame.drawn + .2 && e.frame.drawn <= e.tick + .2);
    }
  } catch (error) {
    row.error = error.message;
    console.error(config, flags, row.error);
    process.exitCode = 1;
  } finally {
    Object.assign(row, await page.evaluate(()=>window.samples).catch(()=>({})));
    writeFileSync(out+'/input.json',JSON.stringify(results,null,2));
    await page.close().catch(()=>{});
  }
  for (const phase of [0,1,2]) {
    const samples = row.events.filter(e => e.phase === phase && e.verified);
    if (!samples.length) continue;
    const med = fn => samples.map(fn).sort((a,b)=>a-b)[Math.floor((samples.length-1)/2)].toFixed(1);
    console.log(config,flags,phase,samples.length,'dispatch',med(e=>e.at-e.sourceAt),
      'canvas',med(e=>e.frame.drawn-e.at),'DOM tick',med(e=>e.tick-e.sourceAt));
  }
}

async function run(config,args,variants) {
  const browser = await chromium.launch({channel:'chrome',headless:true,args});
  try {
    console.log('Chrome',browser.version(),config);
    for (const [i,flags] of variants.entries()) await measure(browser,config,flags,i+1);
  } finally {
    await browser.close();
  }
}

const paired = process.env.WHIT_COMPARE === 'paired';
const order = paired ? ['main','combined','combined','main']
  : ['main','defer','worker','raw','worker&raw','main'];
if (process.env.WHIT_PUSH === '1') {
  if (paired) order.splice(0,4,'combined','main','main','combined');
  else order.reverse();
}
await run('stock',[],order);
if (!paired && process.env.WHIT_VIEW !== '1') {
  // Diagnostic only. Keep these results out of the default browser sample.
  await run('timer',['--enable-features=ForceMacVSyncTimerForDebugging'],['main','worker','raw','main']);
}
