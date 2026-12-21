// Independently compare the catalog against the OS compositor, then exercise
// remounting without restarting the guest process or the browser connection.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {readFileSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {setTimeout as sleep} from 'node:timers/promises';

const [tmp, out, endpoint] = process.argv.slice(2);
const require = createRequire(tmp+'/package.json');
const {chromium} = require('playwright-core');
const {PNG} = require('pngjs');
const adb = (...args) => execFileSync('adb', ['-s', process.env.WHIT_SERIAL, ...args],
  {maxBuffer:16*1024*1024, timeout:15000});
const pid = () => adb('shell','pidof','dev.whit.stories').toString().trim();
// A configuration change can shift the component while keeping its socket.
function bounds() {
  const file = adb('exec-out','run-as','dev.whit.stories','cat','files/bounds').toString().trim();
  const [left,top,width,height,owner] = file.split(/\s+/);
  assert.equal(owner,endpoint);
  assert.deepEqual([width,height],['960','576']);
  const values = [left,top,width,height].map(Number);
  assert(values.every(Number.isInteger));
  writeFileSync(out+'/bounds',values.join(' ')+'\n');
  return values;
}
const result = {pid:pid(), remountMs:[]};
const browser = await chromium.launch({channel:'chrome',headless:true});
const page = await browser.newPage({viewport:{width:1280,height:840}});
await page.addInitScript(() => {
  window.framesSeen = 0;
  window.addEventListener('whit-frame', ({detail, target}) => {
    window.framesSeen++;
    window.frame = detail;
    // The probe reads actual pixels, independent of event IDs.
    window.colorAt = (x,y) => {
      const [r,g,b] = target.getContext('2d').getImageData(x,y,1,1).data;
      return (r<<16) | (g<<8) | b;
    };
  },true);
  document.addEventListener('click', e => {
    if (e.target.id === 'reset') window.sentAt = performance.now();
  }, true);
});
async function marker(x,y,rgb) {
  await page.waitForFunction(([x,y,rgb]) => window.colorAt?.(x,y)===rgb,[x,y,rgb],{timeout:5000});
}
try {
  await page.goto(readFileSync(tmp+'/url','utf8').trim());
  // Reconnect to the held last frame after browser-test.mjs.
  await marker(816,432,0xff925c);
  // No browser input. Drive this one gesture through Android's input service.
  const [left,top] = bounds();
  adb('shell','input','swipe',left+100,top+100,left+336,top+360,500);
  await marker(336,360,0xff925c);
  const native = adb('exec-out','run-as','dev.whit.stories','cat','files/contacts.csv').toString();
  writeFileSync(out+'/with-android-swipe.csv', native);
  const rows = native.trim().split('\n').map(line=>line.split(','));
  const phases = rows.slice(rows.findLastIndex(r=>r[1]==='B')).map(r=>r[1]).join('');
  assert.match(phases,/^BM+E$/);
  result.osMoves = phases.length-2;

  const rect = await page.locator('#screen').boundingBox();
  for (let i=0;i<10;i++) {
    await page.click('#reset');
    await marker(480,288,0x659fff);
    result.remountMs.push(await page.evaluate(()=>window.frame.drawn-window.sentAt));
    await page.mouse.move(rect.x+80,rect.y+120);
    await page.mouse.down();
    await marker(240,360,0x45f0af);
    await page.mouse.move(rect.x+220,rect.y+60);
    await marker(660,180,0x45f0af);
    if (i===0) {
      const log = adb('logcat','-d','--pid='+result.pid,'-s','WhitStory:I').toString();
      assert.match(log,/Restored contact 1\b/);
      console.log('Verified move after Activity recreation during press');
    }
    if (i===9) {
      await sleep(350);
      // The full screen stays in test memory. Compare only the component.
      const [left,top,width,height] = bounds();
      const screen = PNG.sync.read(adb('exec-out','screencap','-p'));
      const canvas = PNG.sync.read(Buffer.from(await page.locator('#screen').evaluate(
        c=>c.toDataURL().split(',')[1]),'base64'));
      const crop = new PNG({width,height});
      PNG.bitblt(screen,crop,left,top,width,height,0,0);
      writeFileSync(out+'/compositor.png', PNG.sync.write(crop));
      writeFileSync(out+'/browser.png', PNG.sync.write(canvas));
      assert.equal(canvas.width,width);
      assert.equal(canvas.height,height);
      let changed=0, aboveTwo=0, max=0;
      for (let p=0;p<crop.data.length;p+=4) {
        let difference=0;
        for(let c=0;c<3;c++) difference=Math.max(difference,Math.abs(crop.data[p+c]-canvas.data[p+c]));
        max=Math.max(max,difference);
        if(difference) changed++;
        if(difference>2) aboveTwo++;
      }
      result.compare = {pixels:width*height, changed, aboveTwo, max};
      assert(aboveTwo<width*height*.001, JSON.stringify(result.compare));
    }
    await page.mouse.up();
    await marker(660,180,0xff925c);
  }
  assert.equal(pid(),result.pid);
  assert(result.remountMs.every(v=>v>0));
  await page.click('#reset');
  await marker(480,288,0x659fff);
  const count = await page.evaluate(()=>window.framesSeen);
  await sleep(3000);
  result.idleFrames = await page.evaluate(()=>window.framesSeen)-count;
  assert.equal(result.idleFrames,0);
  assert.equal(await page.textContent('#status'),'Live');
} finally {
  console.log('Session', JSON.stringify(result));
  writeFileSync(out+'/session.json', JSON.stringify(result,null,2));
  await browser.close();
}
