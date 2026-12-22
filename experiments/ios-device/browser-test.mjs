// The observer reads the real canvas. Nothing in this test paints the component.
import assert from 'node:assert/strict';
import {readFileSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {setTimeout as sleep} from 'node:timers/promises';
const [tmp, out] = process.argv.slice(2);
const {chromium} = createRequire(tmp + '/package.json')('playwright-core');
const url = readFileSync(tmp + '/url', 'utf8').trim();
const browser = await chromium.launch({channel: 'chrome', headless: true});
const page = await browser.newPage({viewport:{width:1280,height:840}, deviceScaleFactor:1});
console.log('Chrome', browser.version());
page.on('pageerror', error => console.error(error.message));
page.on('console', msg => { if (msg.type() === 'error') console.error(msg.text()); });

await page.addInitScript(() => {
  const p = window.probe = { idle: [], inputs: [], pixels: [], captures: 0, lost: 0, magenta: 0, mode: 'ready' };
  window.addEventListener('pointerdown', e => {p.pointer = e.pointerId;}, true);
  window.addEventListener('gotpointercapture', () => {p.captures++;}, true);
  window.addEventListener('lostpointercapture', () => {p.lost++;}, true);
  window.addEventListener('whit-input', e => {
    p.inputs.push({...e.detail, mode: p.mode});
  }, true);
  window.addEventListener('whit-frame', e => {
    const {seq, drawn} = e.detail;
    const canvas = e.target;
    const {width:w,height:h} = canvas;
    const data = canvas.getContext('2d').getImageData(0,0,w,h).data;
    // Also inspect every border pixel for leakage from the magenta surround.
    function edge(x,y) {
      const i=(w*y+x)*4;
      if (data[i]>240 && data[i+1]<20 && data[i+2]>240) p.magenta++;
    }
    for(let u=0;u<w;u++) {edge(u,0); edge(u,h-1);}
    for(let v=0;v<h;v++) {edge(0,v); edge(w-1,v);}
    const colors = [[101,159,255],[69,240,175],[255,146,92]];
    const totals = colors.map(()=>[0,0,0]);
    for (let y=0;y<h;y+=4) for (let x=0;x<w;x+=4) {
      const i=(y*w+x)*4, r=data[i], g=data[i+1], b=data[i+2];
      if (r>240 && g<20 && b>240) p.magenta++;
      if (g<100) continue;
      for (let k=0;k<3;k++) {
        const c=colors[k];
        if (Math.max(Math.abs(c[0]-r),Math.abs(c[1]-g),Math.abs(c[2]-b)) > 20) continue;
        totals[k][0]++;
        totals[k][1]+=x;
        totals[k][2]+=y;
      }
    }
    const color=totals.findIndex(([n])=>n>=85 && n<=200);
    if (color === -1) return;
    const [n,sx,sy]=totals[color];
    const x=sx/n/w, y=sy/n/h;
    const frame={...e.detail,x,y,color,mode:p.mode,checked:performance.now()};
    // Several writes can land in one refresh interval.
    requestAnimationFrame(t => {frame.raf=t;});
    p.pixels.push(frame);
    const input=p.inputs.at(-1);
    if (!input || input.id !== frame.id || input.drawn !== undefined || color !== (input.phase===2?2:1)) return;
    const goalX = Math.max(10/320, Math.min(310/320, input.x));
    const goalY = Math.max(10/192, Math.min(182/192, input.y));
    if (Math.hypot(goalX-x,goalY-y) > 0.012) return;
    input.drawn=drawn;
    input.seq=seq;
    input.canvasMs=drawn-input.at;
    requestAnimationFrame(() => {input.nextMs=performance.now()-input.at;});
  }, true);
});

async function mode(name) { await page.evaluate(value=>{window.probe.mode=value},name); }
let expected=0, requested;
async function matched(phase, target=requested) {
  expected++;
  await page.waitForFunction(n => window.probe.inputs[n-1]?.nextMs !== undefined, expected, {timeout:12000});
  const last = await page.evaluate(i => window.probe.inputs[i-1],expected);
  assert.equal(last.phase,phase);
  // The expected position comes from the driver, independent of the DOM transform.
  assert(Math.abs(last.x-target.x)*rect.width<1.1 && Math.abs(last.y-target.y)*rect.height<1.1,
    'Unexpected browser coordinates: '+JSON.stringify({last,target}));
  assert(last.canvasMs >= 0 && last.nextMs >= last.canvasMs);
}
let rect;
async function move(x,y) {
  requested = {x:Math.max(0,Math.min(1,x)),y:Math.max(0,Math.min(1,y))};
  await page.mouse.move(rect.x+rect.width*x, rect.y+rect.height*y);
}
async function press(x,y) {
  await move(x,y);
  await page.mouse.down();
  await matched(0);
}
async function release() {
  await page.mouse.up();
  await matched(2);
}
try {
  await page.goto(url, {waitUntil:'domcontentloaded'});
  await page.waitForFunction(() => window.probe.pixels.some(p=>p.color===0 &&
    Math.hypot(p.x-.5,p.y-.5)<.01), null, {timeout:60000});
  await page.evaluate(() => new Promise(resolve => {
    function tick(t) {
      window.probe.idle.push(t);
      if (window.probe.idle.length < 13) requestAnimationFrame(tick);
      else resolve();
    }
    requestAnimationFrame(tick);
  }));
  await page.screenshot({path:out+'/ready.png'});
  for (const width of [320,480]) {
    if (width === 480) await page.click('#size');
    rect=await page.locator('#screen').boundingBox();
    assert.equal(rect.width,width);
    assert.equal(rect.height,width*.6);
    await mode('paced-'+width);
    await press(.18,.22);
    for (const y of [.24,.41,.62,.78]) {
      for (const x of (y===.24 || y===.62 ? [.33,.5,.67,.84] : [.67,.5,.33,.16])) {
        await move(x,y);
        await matched(1);
      }
    }
    await page.screenshot({path:out+'/drag-'+width+'.png'});
    const png = await page.locator('#screen').evaluate(canvas=>canvas.toDataURL().split(',')[1]);
    writeFileSync(out+'/crop-'+width+'.png',Buffer.from(png,'base64'));
    await release();
    console.log('Matched press, 16 moves and lift at CSS width',width);
  }
  await mode('outside');
  await press(.62,.7);
  await move(-.08,.35);
  await matched(1);
  await release();
  await mode('outside-corner');
  await press(.25,.3);
  await move(1.07,1.08);
  await matched(1);
  await release();
  await mode('lost-capture');
  await press(.32,.62);
  // A pending capture may be withdrawn before gotpointercapture fires.
  await move(.38,.57);
  await matched(1);
  const beforeLoss = requested;
  const previous = await page.evaluate(()=>{
    const c=document.querySelector('#screen');
    if (!c.hasPointerCapture(window.probe.pointer)) throw Error('No capture to release');
    const count=window.probe.lost;
    c.releasePointerCapture(window.probe.pointer);
    return count;
  });
  await move(.43,.52);
  await matched(2,beforeLoss);
  assert.equal(await page.evaluate(()=>window.probe.lost),previous+1);
  await page.mouse.up();

  // Open-loop drag after both boundary cases. Each waypoint advances without
  // waiting for a response. Require motion before the lift and a visible end.
  await mode('continuous');
  await press(.15,.28);
  for (let i=1;i<=30;i++) {
    await move(.15+.7*i/30,.28+.47*i/30);
    await sleep(35);
  }
  await page.mouse.up();
  await page.waitForFunction(() => {
    const end=window.probe.inputs.at(-1);
    return end.phase===2 && end.nextMs !== undefined;
  },null,{timeout:12000});
  await page.screenshot({path:out+'/released.png'});
  // Drive real Chrome mouse events at fixed deadlines. Do not serialize
  // them on Playwright replies. Count what actually reached the page.
  expected = await page.evaluate(() => window.probe.inputs.length);
  await mode('burst');
  await press(.15,.28);
  const start=performance.now(), queued=[];
  const deadlines=[];
  for (let i=1;i<=60;i++) {
    await sleep(Math.max(0, start + i*1000/60 - performance.now()));
    deadlines.push(performance.now()-start);
    queued.push(move(.15+.7*i/60,.28+.47*i/60));
  }
  await Promise.all(queued);
  await page.mouse.up();
  await page.waitForFunction(() => {
    const end=window.probe.inputs.at(-1);
    return end.phase===2 && end.nextMs !== undefined;
  },null,{timeout:12000});
  await page.evaluate(times => {window.probe.driverMs=times;}, deadlines);
  const trace=await page.evaluate(()=>window.probe);
  assert.equal(trace.magenta,0,'Uncropped pixels reached canvas');
  const live=trace.pixels.filter(f=>f.mode==='continuous' && f.color===1 &&
    f.drawn < trace.inputs.find(i=>i.mode==='continuous' && i.phase===2).at && f.x>.2 && f.x<.8);
  assert(live.length>=2, 'Missing in-flight movement');
  assert.deepEqual(trace.inputs.filter(i=>i.mode==='continuous' && i.phase!==1).map(i=>i.phase),[0,2]);
  console.log('Continuous drag, intermediate frames before lift:', live.length);
  const sizes=trace.pixels.map(f=>f.bytes).sort((a,b)=>a-b);
  console.log('Median bytes per frame', sizes[Math.floor(sizes.length/2)]);
  const samples=trace.inputs.filter(i=>i.mode.startsWith('paced-') && i.phase===1);
  assert.equal(samples.length,32);
  for (const field of ['canvasMs','nextMs']) {
    const times=samples.map(row=>row[field]).sort((a,b)=>a-b);
    const at=p=>times[Math.ceil(times.length*p)-1].toFixed(1);
    console.log(field,'n',times.length,'p50',at(.5),'p95',at(.95),'max',at(1));
  }
} finally {
  const trace=await page.evaluate(()=>window.probe).catch(()=>null);
  if (trace) {
    console.log('Trace',trace.inputs.length,trace.pixels.length,JSON.stringify(trace.inputs.at(-1)),JSON.stringify(trace.pixels.at(-1)));
    writeFileSync(out+'/browser.json', JSON.stringify(trace,null,2));
  }
  await page.screenshot({path:out+'/last.png',timeout:5000}).catch(()=>{});
  await browser.close();
}
