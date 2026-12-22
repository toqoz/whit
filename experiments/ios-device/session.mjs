// Only this test fixture understands the app-container FIFO. No persistent daemon.
import assert from 'node:assert/strict';
import {spawn, execFileSync} from 'node:child_process';
import {createRequire} from 'node:module';
import {readFileSync, writeFileSync, openSync, constants, writeSync, closeSync} from 'node:fs';
import {setTimeout as sleep} from 'node:timers/promises';
import {once} from 'node:events';

const [tmp, out, udid, docs, firstGuest, bridge, owner] = process.argv.slice(2);
const {chromium} = createRequire(tmp + '/package.json')('playwright-core');
const run = (bin,...args) => execFileSync(bin,args,{encoding:'utf8',timeout:120000}).trim();
const record = (...args) => run('python3','lifetime.py',out,udid,'record',...args);
const simctl = action => run('xcrun','simctl',action,udid,'dev.whit.probe.pad');
let guest = Number(firstGuest);
const root = record('guest='+guest,'driver='+process.pid);
const host = record('bridge='+bridge);
const result = {trials:[], idle:{}};
const save = name => writeFileSync(out+'/'+name+'.json',JSON.stringify(result,null,2)+'\n');
const read = path => readFileSync(path,'utf8').trim();
function state() {
  const [pid, mounted, released] = read(docs+'/session.txt').split(' ').map(Number);
  return {pid, mounted, released};
}

async function until(check, label, ms=20000) {
  const end=performance.now()+ms;
  do {
    const value=check();
    if (value) return value;
    await sleep(10);
  } while (performance.now()<end);
  throw Error('Timeout waiting for '+label);
}
async function mount() {
  const previous = state();
  assert.equal(previous.pid, guest);
  const fd = openSync(docs+'/switch',constants.O_WRONLY|constants.O_NONBLOCK|constants.O_NOFOLLOW);
  try { writeSync(fd,'+'); } finally { closeSync(fd); }
  await until(()=>state().mounted===previous.mounted+1,'remount');
  assert.equal(state().pid,guest);
}

let browser, camera, page, pid, rect;
const frames=()=>read(out+'/watch.csv').split('\n').slice(1);
function marker(start,color,x,y) {
  return until(()=>{
    for (const line of frames().slice(start)) {
      const [time,,c,a,b,count]=line.split(',');
      if (count && c===color && Math.abs(Number(a)-x)<2 && Math.abs(Number(b)-y)<2 && Number(time)>0)
        return Number(time);
    }
  }, color+' marker '+x+','+y);
}

async function measure(name, seconds=10, hasGuest=true) {
  assert(!camera);
  await sleep(1500);
  const args = ['--tree',root,'host='+host,'bridge='+bridge];
  if (pid) args.push('--tree','browser='+pid);
  if (hasGuest) args.push('guest='+guest);
  const sample=JSON.parse(run(tmp+'/usage',String(seconds),...args));
  result.idle[name]=sample;
  console.log('Idle',name,JSON.stringify(sample));
  save('partial');
  assert(sample.sim && sample.host && sample.bridge && (!hasGuest || sample.guest));
  assert(sample.sim.end_count>1,'Missing Simulator children');
}

let inputID=0;
async function touch(phase,x,y) {
  const before=frames().length;
  if (phase!==2) await page.mouse.move(rect.x+x,rect.y+y);
  if (phase===0) await page.mouse.down();
  if (phase===2) await page.mouse.up();
  const display=await marker(before,phase===2?'R':'G',x,y);
  const id=++inputID;
  const row=await page.evaluate(id=>window.contacts[id-1],id);
  assert(row && row.id===id && row.phase===phase && row.hid>0 && display>=row.hid);
  return {...row,display,ms:display-row.hid};
}

async function trial(kind) {
  let readyMs=null;
  if (kind!=='initial') {
    const start=frames().length;
    const begin=performance.now();
    if (kind==='restart') {
      simctl('terminate');
      const next=Number(simctl('launch').split(':').at(-1));
      assert(next>1 && next!==guest);
      guest=next;
      await until(()=>state().pid===guest,'fresh fixture',60000);
    } else await mount();
    await marker(start,'B',160,96);
    readyMs=performance.now()-begin;
  }
  // Same settling period after seeing blue, with no contact during switching.
  await sleep(250);
  const touches=[await touch(0,62,65),await touch(1,244,131),await touch(2,244,131)];
  const trace=read(docs+'/guest.csv').split('\n').map(line=>line.split(','));
  assert.equal(trace.length,3);
  for (const [i,t] of touches.entries()) {
    const [phase,ms,x,y]=trace[i];
    assert.equal(phase,'BME'[i]);
    assert(Math.abs(Number(x)-t.x)*320<2 && Math.abs(Number(y)-t.y)*192<2);
    assert(t.hid<=Number(ms) && Number(ms)<=t.display);
    t.guest=Number(ms);
  }
  if (kind==='restart') assert.equal(record('guest='+guest),root);
  const current=state();
  assert.equal(current.pid,guest);
  result.trials.push({kind,readyMs,...current,touches});
  console.log('Trial',kind,guest,current.mounted,'switch',readyMs,'ms',touches.map(t=>t.ms.toFixed(1)));
  save('partial');
}

async function closeCamera() {
  if (!camera) return;
  const child=camera;
  const exit=once(child,'close');
  child.stdin.end();
  const done=await Promise.race([exit,sleep(8000,null,{ref:false})]);
  if (!done) child.kill();
  camera=null;
  assert(done && done[0]===0,'Window observer failed');
}

async function stress() {
  const before=state();
  for (let i=0;i<100;i++) {
    await mount();
    await sleep(40);
  }
  await sleep(1000);
  const after=state();
  result.stress={before,after};
  console.log('View lifetime',result.stress);
  assert.equal(after.mounted-before.mounted,100);
  assert.equal(after.released,after.mounted-1);
}

try {
  browser=await chromium.launch({channel:'chrome',headless:false,
    args:['--window-position=10,38','--window-size=800,680']});
  const cdp=await browser.newBrowserCDPSession();
  pid=(await cdp.send('SystemInfo.getProcessInfo')).processInfo.find(p=>p.type==='browser').id;
  await cdp.detach();
  record('browser='+pid);
  page=await browser.newPage({viewport:{width:800,height:580},deviceScaleFactor:1});
  await page.addInitScript(()=>{
    window.contacts=[];
    window.addEventListener('whit-input',e=>window.contacts.push({...e.detail}),true);
    window.addEventListener('whit-frame',e=>{
      const {id,hid,ingress,sent,received}=e.detail;
      const t=window.contacts[id-1];
      if (t && !t.hid) Object.assign(t,{hid,ingress,sent,received});
    },true);
  });
  await page.goto(read(tmp+'/url'),{waitUntil:'domcontentloaded'});
  await page.bringToFront();
  await page.waitForFunction(()=>document.querySelector('#status').textContent==='Live' &&
    document.visibilityState==='visible',null,{timeout:90000,polling:100});
  rect=await page.locator('#screen').boundingBox();
  assert.equal(rect.width,320);
  assert.equal(rect.height,192);
  await measure('fresh');
  camera=spawn(tmp+'/watch',['web',String(pid)],{cwd:out,stdio:['pipe','pipe','inherit']});
  const started=once(camera.stdout,'data');
  record('observer='+camera.pid);
  const ready=await Promise.race([started,sleep(18000,null,{ref:false})]);
  assert(ready && ready[0].toString().trim()==='ready','Missing window observer');
  await trial('initial');
  // ABBA then BAAB. Every restart is a real replacement of the guest PID.
  for (const letter of 'ABBABAAB') await trial(letter==='A'?'restart':'remount');
  await closeCamera();
  await measure('used');
  await stress();
  await measure('remounted');
  await measure('settled',15);
  // Removing the guest view process keeps the same device and browser alive.
  simctl('terminate');
  await measure('withoutGuest',10,false);
  guest=Number(simctl('launch').split(':').at(-1));
  await until(()=>state().pid===guest,'final fixture',60000);
  assert.equal(record('guest='+guest),root);
  await measure('relaunched');
  await browser.close();
  browser=null;
  pid=null;
  await measure('noBrowser');
  save('session');
  const signal=process.env.WHIT_TEST_STOP;
  if (signal) {
    assert(['INT','TERM'].includes(signal) && process.ppid===Number(owner) && Number(owner)>1);
    console.log('Sending SIG'+signal+' to the owning session with bridge, host and guest running');
    process.kill(process.ppid,'SIG'+signal);
    await sleep(5000);
    throw Error('Session did not stop the driver');
  }
} finally {
  if (camera) camera.kill();
  if (browser) await browser.close();
}
