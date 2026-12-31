// A browser driver for the shared viewer. Observe the streamed pixels without
// drawing on either canvas or consulting the guest's input acknowledgements.
import assert from 'node:assert/strict';
import {mkdirSync, readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';

const [tmp, out, address, mode = 'both'] = process.argv.slice(2);
const url = address === '-' ? readFileSync(0, 'utf8').trim() : address;
const {chromium} = createRequire(resolve(tmp, 'package.json'))('playwright-core');
const platforms = ['ios', 'android'];
assert.ok(mode === 'both' || platforms.includes(mode));
const requested = mode === 'both' ? platforms : [mode];
const live = [];
const pressed = new Set();
mkdirSync(out, {recursive:true});
const executablePath = process.env.CHROMIUM_PATH;
const browser = await chromium.launch(executablePath ? {executablePath} : {channel:'chrome'});
const page = await browser.newPage({viewport:{width:1280,height:840},hasTouch:true});
const card = name => page.locator('section[data-platform="'+name+'"]');
const canvas = name => card(name).locator('canvas');
const blue = 0x659fff, mint = 0x45f0af, orange = 0xff925c;
// Screenshots are evidence for a person. The canvas checks decide the result,
// so a loaded host that cannot encode one in time only loses the picture.
const capture = name => page.screenshot({path:resolve(out,name),fullPage:true})
  .catch(error => console.error('Screenshot '+name+':',error.message.split('\n')[0]));
await page.addInitScript(() => {
  for (const type of ['whit-input','whit-frame']) {
    window.addEventListener(type, ({target,detail}) => {
      // A later correct frame must not mask a flash of the iOS home screen.
      if (type === 'whit-frame' && !target[type] && target.closest('[data-platform=ios]')) {
        target.firstCenter = target.getContext('2d').getImageData(target.width/2,target.height/2,1,1).data;
      }
      target[type] = detail;
    }, true);
  }
});

// On CI, an app on a freshly booted iPhone can block for more than a minute
// at its first touch or its first SwiftUI view. Wait for it, but say so.
const patience = 150000;
const slow = (name, what, since) => {
  const seconds = (Date.now()-since)/1000;
  if (seconds > 5) console.log(name,'took',seconds.toFixed(1),'s to',what);
};

// The width of the stage in points, as the page shows it at 1×.
let stageWidth;

async function marker(name, x, y, rgb, first = false) {
  const started = Date.now();
  await page.waitForFunction(([name,x,y,rgb,first]) => {
    const c = document.querySelector('section[data-platform="'+name+'"] canvas');
    const near = ([r,g,b]) =>
      Math.max(Math.abs(r-(rgb>>16)),Math.abs(g-((rgb>>8)&255)),Math.abs(b-(rgb&255))) < 6;
    if (first && !near(c.firstCenter)) throw Error('Unexpected first iOS frame: '+c.firstCenter);
    // The frame may already have arrived. Otherwise read the canvas right
    // after putImageData, even if Chrome pauses animation frame callbacks.
    // Every frame has the pixels of the stage, at three per point.
    const style = getComputedStyle(document.body);
    const w = 3*style.getPropertyValue('--stage-width'), h = 3*style.getPropertyValue('--stage-height');
    function matches() {
      if (c.width !== w || c.height !== h) return false;
      return near(c.getContext('2d').getImageData(x*w,y*h,1,1).data);
    }
    if (matches()) return true;
    return new Promise((resolve, reject) => {
      const section = c.closest('section');
      // No frame will follow from an app that has gone.
      const poll = setInterval(() => {
        if (section.dataset.state === 'Disconnected') done(() => reject(Error('The preview was lost')));
      }, 250);
      function done(finish) {
        c.removeEventListener('whit-frame',check);
        clearInterval(poll);
        finish();
      }
      function check() { if (matches()) done(() => resolve(true)); }
      c.addEventListener('whit-frame',check);
    });
  }, [name,x,y,rgb,first], {timeout:patience}).catch(async cause => {
    console.error(name, await canvas(name).evaluate((c,[x,y]) => ({
      state: c.closest('section').dataset.state, box:c.getBoundingClientRect().toJSON(),
      input:c['whit-input'], frame:c['whit-frame'],
      rgba:Array.from(c.getContext('2d').getImageData(x*c.width,y*c.height,1,1).data),
    }), [x,y]).catch(error => error.message));
    await page.screenshot({path:resolve(out,'failed.png'),fullPage:true,timeout:5000})
      .catch(error => console.error('Failure screenshot:',error.message));
    throw Error(name+' did not render '+rgb.toString(16)+' at '+x+', '+y,{cause});
  });
  slow(name,'draw its marker',started);
}

// A canvas is as wide as its scale asks, unless its card is narrower.
async function fits(pad, box, width) {
  const room = await pad.evaluate(c => {
    const style = getComputedStyle(c.parentElement);
    return c.parentElement.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  });
  assert.ok(Math.abs(box.width - Math.min(width, room)) < 1, `Expected ${width} px in ${room}, not ${box.width}`);
}

async function drag(name, width) {
  const pad = canvas(name);
  await pad.scrollIntoViewIfNeeded();
  const box = await pad.boundingBox();
  if (width) await fits(pad, box, width);
  const direction = name === 'ios' ? 1 : -1;
  let x, y;
  for (let i=0; i<=4; i++) {
    x = .5 + direction*(i-2)*.125;
    y = .5 - direction*(i-2)*.1;
    await page.mouse.move(box.x+x*box.width,box.y+y*box.height);
    if (!i) await page.mouse.down();
    await marker(name,x,y,mint);
    if (!pressed.has(name)) {
      pressed.add(name);
      console.log('['+name+'] OK  First press');
    }
    // This is a paced drag. Allow UIKit to deliver each distinct sample
    // even when the previous frame reached the browser in under one vsync.
    if (name === 'ios') await new Promise(resolve => setTimeout(resolve,35));
  }
  await page.mouse.up();
  await marker(name,x,y,orange);
}

// Check that an interaction on one side leaves every pixel of its peer alone.
async function isolated(name, action) {
  const other = live.find(platform => platform !== name);
  if (other) await canvas(other).evaluate(c => {window.peer = c.toDataURL();});
  await action();
  if (other) assert.ok(await canvas(other).evaluate(c => c.toDataURL() === window.peer),
    name+' changed '+other);
}

async function reset(name) {
  await card(name).locator('[data-field=reset]').click();
  await marker(name,.5,.5,blue);
}

// Real components have no known colors. Compare whole canvases instead, once
// two samples in a row agree that an animation has finished.
async function settled(name, reason, save, {from, min = 0, max = Number.MAX_SAFE_INTEGER} = {}) {
  // waitForFunction takes the promise of an async predicate for success.
  const sample = () => page.evaluate(async ([name, from, min, max, slot]) => {
    const c = document.querySelector('section[data-platform="'+name+'"] canvas');
    const read = () => c.getContext('2d').getImageData(0,0,c.width,c.height).data;
    const count = (a, b) => {
      let n = 0;
      for (let i=0; i<a.length; i+=4)
        if (Math.max(Math.abs(a[i]-b[i]),Math.abs(a[i+1]-b[i+1]),Math.abs(a[i+2]-b[i+2])) > 8) n++;
      return n;
    };
    const before = read();
    await new Promise(resolve => setTimeout(resolve,250));
    const after = read();
    window.shots ??= {};
    const moving = count(before, after);
    const changed = from ? count(after, window.shots[name+from]) : min;
    const done = !moving && changed >= min && changed <= max;
    if (done) window.shots[name+slot] = after;
    return {done, moving, changed};
  }, [name, from ?? null, min, max, save]);
  const started = Date.now();
  let result;
  do {
    result = await sample();
    if (result.done) return slow(name,'settle',started);
  } while (Date.now() - started < patience);
  await capture('failed.png');
  throw Error(name+' '+reason+': '+JSON.stringify(result)+', expected '+min+' to '+max+' changed pixels');
}

// Select each registered story once, use it and reset it on every side that
// has it. A side without the story must say so and keep its stream alive.
async function stories() {
  const lists = await page.evaluate(() => fetch('stories').then(r => r.json()));
  const ids = [...new Set(live.flatMap(name => lists[name].map(story => story.id)))];
  if (process.env.WHIT_REQUIRE_STORIES)
    for (const name of live) assert.ok(lists[name].length > 1, 'No stories registered on '+name);
  // Start each story from the pad, so that every side has a known picture.
  async function pad() {
    await page.click('nav [data-story=position-pad]');
    for (const name of live) await marker(name,.5,.5,blue);
  }
  if (ids.length > 1) for (const name of live) await settled(name,'did not settle','pad');
  for (const id of ids.filter(id => id !== 'position-pad')) {
    await page.click('nav [data-story="'+id+'"]');
    assert.equal(await page.locator('nav [aria-current=true]').getAttribute('data-story'),id);
    const having = live.filter(name => lists[name].some(story => story.id === id));
    for (const name of live.filter(name => !having.includes(name))) {
      await card(name).getByText(/^No .* story on /).waitFor();
      assert.ok(!await canvas(name).isVisible() && await card(name).locator('[data-field=reset]').isDisabled());
      assert.equal(await card(name).getAttribute('data-state'),'Live');
    }
    for (const name of having) await settled(name,'did not show '+id,'initial',{from:'pad',min:400});
    if (live.every(name => having.includes(name))) await capture('story-'+id+'.png');
    for (const name of having) await isolatedStory(name, having, async () => {
      const box = await canvas(name).boundingBox();
      const move = x => page.mouse.move(box.x+x*box.width,box.y+box.height/2);
      await move(.5);
      await page.mouse.down();
      // A slider needs a drag. Click the others without holding, so that the
      // release follows the press at once.
      if (id === 'slider') {
        for (const x of [.55,.6,.65,.7]) {
          await page.waitForTimeout(40);
          await move(x);
        }
        await page.waitForTimeout(80);
      }
      await page.mouse.up();
      await settled(name,'did not respond in '+id,'used',{from:'initial',min:60});
      await card(name).locator('[data-field=reset]').click();
      await settled(name,'did not reset '+id,'reset',{from:'initial',max:40});
    });
    console.log(having.join(' and '),'verified story',id);
    await pad();
  }
}

// Your own components have no known pixels, and may not react to a tap. Check
// that each one arrives and draws something, and keep a picture of it.
async function gallery() {
  const lists = await page.evaluate(() => fetch('stories').then(r => r.json()));
  const ids = [...new Set(live.flatMap(name => lists[name].map(story => story.id)))];
  const frames = name => card(name).locator('[data-field=frames]').innerText().then(Number);
  for (const [i, id] of ids.entries()) {
    const having = live.filter(name => lists[name].some(story => story.id === id));
    // Each app starts on the pad and sends that picture first, so the first
    // story shows only from the second frame on.
    const before = i ? await Promise.all(having.map(frames)) : having.map(() => 1);
    // The page has already selected the first one.
    if (i) {
      const {component} = having.map(name => lists[name].find(story => story.id === id))[0];
      // The page hides the list of components when there is only one.
      const tab = page.locator('nav button').getByText(component, {exact:true});
      if (await tab.isVisible()) await tab.click();
      const state = page.locator('.states [data-story="'+id+'"]');
      if (await state.isVisible()) await state.click();
      assert.equal(new URL(page.url()).hash,'#'+id);
    }
    for (const [k, name] of having.entries()) {
      const started = Date.now();
      let drawn = 0;
      while (!drawn || await frames(name) <= before[k]) {
        if (Date.now() - started > patience) {
          if (drawn && i) {
            console.log(name,id,'looks exactly like the story before it');
            break;
          }
          await capture('failed.png');
          throw Error(name+(drawn ? ' never replaced its start screen with ' : ' drew nothing for ')+id);
        }
        await page.waitForTimeout(100);
        drawn = await canvas(name).evaluate(c => {
          const pixels = new Uint32Array(c.getContext('2d').getImageData(0,0,c.width,c.height).data.buffer);
          return pixels.filter(pixel => pixel !== pixels[0]).length;
        });
      }
      slow(name,'show '+id,started);
      console.log('['+name+'] OK  '+id);
    }
    await page.waitForTimeout(400);
    await capture('story-'+id+'.png');
  }
  // The address keeps the choice. An app that already shows the story draws
  // nothing new for a page that connects again.
  const last = ids.at(-1);
  await page.reload();
  for (const name of live.filter(name => lists[name].some(story => story.id === last))) {
    await card(name).getByText('Live',{exact:true}).waitFor();
    assert.ok(await canvas(name).isVisible(), name+' hides '+last+' after a reload');
    console.log('['+name+'] OK  '+last+' after a reload');
  }
}

async function isolatedStory(name, having, action) {
  const other = having.find(platform => platform !== name);
  if (other) await settled(other,'was still moving','peer');
  await action();
  if (other) await settled(other,'changed with '+name,'after',{from:'peer',max:0});
}

async function twoFingers() {
  const cdp = await page.context().newCDPSession(page);
  const boxes = await Promise.all(platforms.map(name => canvas(name).boundingBox()));
  const check = (points, color) => Promise.all(points.map(([x,y],id) =>
    marker(platforms[id],x,y,color)));
  async function send(type, points) {
    const touchPoints = points.map(([x,y],id) => ({
      id,x:boxes[id].x+x*boxes[id].width,y:boxes[id].y+y*boxes[id].height,
    }));
    await cdp.send('Input.dispatchTouchEvent',{type,touchPoints});
    await check(points,mint);
  }
  await send('touchStart',[[.2,.75],[.8,.25]]);
  await send('touchMove',[[.4,.5],[.8,.25]]);
  const end = [[.7,.3],[.25,.65]];
  await send('touchMove',end);
  await capture('together.png');
  await cdp.send('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
  await check(end,orange);
  await cdp.detach();
  console.log('Verified overlapping contacts across both canvases');
}

// In the stacked layout, hold a drag on the lower canvas while the upper
// stream connects and drops. The same screen Y must still hit the same row.
async function changingPeer() {
  const {ios} = await page.evaluate(() => fetch('sessions').then(r => r.json()));
  const gate = Promise.withResolvers();
  let peer;
  await page.routeWebSocket(ios, async socket => {
    peer = socket;
    await gate.promise;
    socket.connectToServer();
  });
  await page.setViewportSize({width:720,height:1200});
  await page.reload();
  await page.click('#size');
  await canvas('android').waitFor();
  await canvas('android').scrollIntoViewIfNeeded();
  const box = await canvas('android').boundingBox();
  await fits(canvas('android'), box, stageWidth*1.5);
  assert.equal(await card('ios').getAttribute('data-state'),'Starting');
  const move = x => page.mouse.move(box.x+x*box.width, box.y+box.height/2);
  await move(.25);
  await page.mouse.down();
  await marker('android',.25,.5,mint);
  gate.resolve();
  await canvas('ios').waitFor();
  assert.deepEqual(await canvas('android').boundingBox(),box,'Peer start shifted Android');
  await move(.5);
  await marker('android',.5,.5,mint);
  await peer.close();
  await card('ios').getByText('Disconnected',{exact:true}).waitFor();
  assert.deepEqual(await canvas('android').boundingBox(),box,'Peer disconnect shifted Android');
  await move(.75);
  await page.mouse.up();
  await marker('android',.75,.5,orange);
  console.log('Verified stable drag while the other stream connects and disconnects');
}

// Use the sample in every way that a person can.
async function sample() {
  if (live.length < requested.length) {
    // Finish what the healthy side can show on its own.
    for (const name of live) {
      await drag(name,stageWidth);
      await reset(name);
      console.log(name, 'verified drag, release and reset');
    }
    return;
  }
  for (const width of [stageWidth,stageWidth*1.5]) {
    if (width > stageWidth) await page.click('#size');
    const [a,b] = await Promise.all(platforms.map(name => card(name).boundingBox()));
    assert.ok(a.x+a.width <= b.x && Math.abs(a.y-b.y)<2, 'Expected side-by-side previews');
    for (const name of live) await isolated(name, () => drag(name,width));
    if (width > stageWidth) await capture('viewer.png');
    for (const name of live) await isolated(name, () => reset(name));
    console.log(mode, width, 'px, verified drag, release and reset');
  }
  if (mode === 'both') await twoFingers();
  for (const name of live) await reset(name);
  if (!process.env.WHIT_STORIES_BENCHMARK) await stories();
  await page.setViewportSize({width:390,height:844});
  const [a,b] = await Promise.all(platforms.map(name => card(name).boundingBox()));
  assert.ok(a.y+a.height <= b.y, 'Expected stacked previews');
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  for (let i=0; i<3; i++) {
    for (const name of live) await isolated(name, () => drag(name));
  }
  await capture('narrow.png');
  console.log(mode, 'verified narrow layout and input');
  if (mode === 'both') await changingPeer();
}

try {
  await page.goto(url).catch(() => {throw Error('Viewer failed to open');});
  const stageHeight = await page.evaluate(() =>
    Number(getComputedStyle(document.body).getPropertyValue('--stage-height')));
  stageWidth = await page.evaluate(() =>
    Number(getComputedStyle(document.body).getPropertyValue('--stage-width')));
  // Keep both canvases at 1.5× in view, as the default stage is.
  if (stageHeight > 192)
    await page.setViewportSize({width:1280,height:840+Math.ceil((stageHeight-192)*1.5)});
  await page.waitForFunction(() => {
    const cards = [...document.querySelectorAll('section[data-platform]')];
    // Finish checking the healthy side even if its peer failed during boot.
    return cards.length === 2 && cards.every(c => c.dataset.state !== 'Starting');
  }, null, {timeout:mode === 'both' ? 840000 : 600000}).finally(async () => {
    console.log('Startup',await page.locator('section[data-platform]').evaluateAll(
      cards => cards.map(c => [c.dataset.platform,c.dataset.state])));
    // Keep screenshot encoding off the measured path to the first press.
    if (!process.env.WHIT_STORIES_BENCHMARK)
      await capture('startup.png');
  });
  for (const name of platforms) {
    const status = await card(name).locator('[data-field=status]').innerText();
    if (!requested.includes(name)) {
      assert.equal(status.trim(),'Unavailable',name+' is '+status);
    } else if (status.trim() === 'Live' && process.env.WHIT_STORIES_PROJECT) {
      live.push(name);
    } else if (status.trim() === 'Live') {
      await marker(name,.5,.5,blue,name === 'ios');
      live.push(name);
      console.log('['+name+'] OK  First frame');
    }
  }
  const missing = requested.filter(name => !live.includes(name));
  await (process.env.WHIT_STORIES_PROJECT ? gallery : sample)();
  assert.ok(!missing.length,'No live preview for '+missing.join(', '));
} finally {
  await browser.close();
}
