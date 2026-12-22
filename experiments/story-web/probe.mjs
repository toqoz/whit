// Two loopback origins, fresh paths and a disposable Chromium profile.
// This test never opens a real project database or exposes a device.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFileSync, readdirSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {randomUUID} from 'node:crypto';
import {gzipSync} from 'node:zlib';
const [tmp, out] = process.argv.slice(2);
const require = createRequire(tmp+'/package.json');
const {chromium} = require('playwright-core');
const sqlite = tmp+'/node_modules/@sqlite.org/sqlite-wasm/dist/';
const shim = tmp+'/node_modules/@bjorn3/browser_wasi_shim/dist/';
const modules = new Map([
  ...readdirSync(shim,{recursive:true}).filter(k=>k.endsWith('.js')).map(k=>['wasi/'+k,readFileSync(shim+k)]),
  ['wasi.wasm', readFileSync(out+'/wasi.wasm')],
  ...readdirSync(sqlite,{recursive:true}).filter(k=>/\.(m?js|wasm)$/.test(k)).map(k=>[k,readFileSync(sqlite+k)]),
  ['storage.mjs', readFileSync(new URL('./storage.mjs',import.meta.url))],
  ['query.wasm', readFileSync(out+'/query.wasm')],
]);
// Measuring gzip during a request would block the Wasm response.
const requested = new Set();
const servers = [];
async function serve() {
  const server = createServer((req,res)=>{
    const key = new URL(req.url,'http://127.0.0.1').pathname.split('/').slice(2).join('/');
    const worker = key==='storage.mjs';
    res.setHeader('Cache-Control','no-store');
    res.setHeader('Content-Security-Policy',"default-src 'self'; script-src 'self'"+(worker?" 'wasm-unsafe-eval'":""));
    if (key==='') {
      res.setHeader('Content-Type','text/html');
      return res.end('<title>Whit storage probe</title>');
    }
    if(!modules.has(key)){res.writeHead(404);return res.end();}
    res.setHeader('Content-Type',key.endsWith('.wasm')?'application/wasm':'text/javascript');
    requested.add(key);
    res.end(modules.get(key));
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  servers.push(server);
  return 'http://127.0.0.1:'+server.address().port;
}
const a = await serve(), b = await serve();
const browser = await chromium.launch({channel:'chrome'});
const result = {chrome:browser.version(), sizes:{}, operations:[]};

const context = await browser.newContext();
context.on('console',msg=>{if(msg.type()==='error')console.error(msg.text());});
context.on('requestfailed',req=>console.error(req.url(),req.failure()));
const tab = await context.newPage();
async function run(page, origin, action, label) {
  await page.goto(origin+'/'+randomUUID()+'/');
  const response = await page.evaluate(action=>new Promise((resolve,reject)=>{
    const started = performance.now();
    const worker = window.probe = new Worker('storage.mjs',{type:'module'});
    let firstResultMs;
    worker.onmessage = ({data})=>{
      if ('first' in data) firstResultMs = performance.now()-started;
      else resolve({...data,firstResultMs});
    };
    worker.onerror = e=>reject(new Error(e.message || 'Worker could not start'));
    worker.postMessage(action);
    setTimeout(()=>reject(new Error('Worker timeout')),15000);
  }),action);
  result.operations.push({label,...response});
  console.log(label, response);
  return response;
}
const saved = [{note:'Compare the numeric readout'}];
try {
  const first = await run(tab,a,'pin','open empty store');
  assert.equal(first.count,0);
  result.writes = await tab.evaluate(()=>new Promise((resolve,reject)=>{
    const samples = [];
    const worker = window.probe;
    let start;
    function toggle() {
      start = performance.now();
      worker.postMessage(1-samples.length%2);
    }
    worker.onmessage = ({data})=>{
      samples.push({...data,roundTripMs:performance.now()-start});
      if (samples.length === 51) resolve(samples);
      else toggle();
    };
    worker.onerror = e=>reject(new Error(e.message || 'Update failed'));
    setTimeout(()=>reject(new Error('Write timeout')),15000);
    toggle();
  }));
  assert.deepEqual(result.writes.map(w=>w.updated),Array.from({length:51},(_,i)=>1-i%2));
  await tab.evaluate(()=>window.probe.terminate());
  const reopen = await run(tab,a,'read','new session path');
  assert.equal(reopen.count,1);
  assert.deepEqual(reopen.rows,saved);
  assert.deepEqual((await run(tab,b,'read','new port')).rows,[]);
  assert.deepEqual((await run(tab,a,'hold','return to original port')).rows,saved);
  const other = await context.newPage();
  const conflict = await run(other,a,'read','second owner on same port');
  if (conflict.error) assert.match(conflict.error,/NoModificationAllowedError/);
  else assert.deepEqual(conflict.rows,saved);
  await other.close();
  await tab.evaluate(()=>window.probe.terminate());
  assert.deepEqual((await run(tab,a,'uncommitted','open transaction')).rows,[{note:'Uncommitted change'}]);
  await tab.evaluate(()=>window.probe.terminate());
  assert.deepEqual((await run(tab,a,'read','after interrupted edit')).rows,saved);
  // Run the bare clock diagnostic last so it cannot warm the primary path.
  const rust = await run(tab,a,'rust','Bare Rust');
  assert(!rust.error);
  result.clock=rust.clock;
  result.subscribe=rust.subscribe;
  for (const key of requested) {
    const data=modules.get(key);
    result.sizes[key]={raw:data.length,gzip:gzipSync(data,{level:9}).length};
  }
  console.log('Module bytes',result.sizes);
} finally {
  writeFileSync(out+'/web.json',JSON.stringify(result,null,2));
  await browser.close();
  for (const server of servers)server.close();
}
