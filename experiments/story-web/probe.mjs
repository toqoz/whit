// Two loopback origins, fresh paths and a disposable Chromium profile.
// This test never opens a real project database or exposes a device.
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFileSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {randomUUID} from 'node:crypto';
import {gzipSync} from 'node:zlib';
const [tmp, out] = process.argv.slice(2);
const require = createRequire(tmp+'/package.json');
const {chromium} = require('playwright-core');
const sqlite = tmp+'/node_modules/@sqlite.org/sqlite-wasm/dist/';
const modules = new Map([
  ['index.mjs', readFileSync(sqlite+'index.mjs')],
  ['sqlite3.wasm', readFileSync(sqlite+'sqlite3.wasm')],
  ['storage.mjs', readFileSync(new URL('./storage.mjs',import.meta.url))],
  ['query.wasm', readFileSync(out+'/query.wasm')],
]);
const servers = [];
async function serve() {
  const server = createServer((req,res)=>{
    const key = req.url.split('/').pop();
    const worker = key==='storage.mjs';
    res.setHeader('Cache-Control','no-store');
    res.setHeader('Content-Security-Policy',"default-src 'self'; script-src 'self'"+(worker?" 'wasm-unsafe-eval'":""));
    if (key==='') {
      res.setHeader('Content-Type','text/html');
      return res.end('<title>Whit storage probe</title>');
    }
    if(!modules.has(key)){res.writeHead(404);return res.end();}
    res.setHeader('Content-Type',key.endsWith('.wasm')?'application/wasm':'text/javascript');
    res.end(modules.get(key));
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  servers.push(server);
  return 'http://127.0.0.1:'+server.address().port;
}
const a = await serve(), b = await serve();
const browser = await chromium.launch({channel:'chrome'});
const result = {chrome:browser.version(), sizes:{}, operations:[]};
for(const [key, data] of modules)result.sizes[key]={raw:data.length,gzip:gzipSync(data,{level:9}).length};
const context = await browser.newContext();
const tab = await context.newPage();
async function run(page, origin, action, label) {
  await page.goto(origin+'/'+randomUUID()+'/');
  const response = await page.evaluate(action=>new Promise((resolve,reject)=>{
    const worker = window.probe = new Worker('storage.mjs',{type:'module'});
    worker.onmessage = e=>resolve(e.data);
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
  // This is a bare wasm32-unknown-unknown diagnostic, independent of SQLite.
  const {instance} = await WebAssembly.instantiate(modules.get('query.wasm'));
  for (const key of ['clock','subscribe']) {
    try {result[key]=instance.exports[key]();}
    catch(e) {result[key]=String(e);}
  }
  console.log('Bare Rust',result.clock,result.subscribe);
  assert.deepEqual((await run(tab,a,'pin','write')).rows,saved);
  assert.deepEqual((await run(tab,a,'read','new session path')).rows,saved);
  assert.deepEqual((await run(tab,b,'read','new port')).rows,[]);
  assert.deepEqual((await run(tab,a,'hold','return to original port')).rows,saved);
  const other = await context.newPage();
  const conflict = await run(other,a,'read','second owner on same port');
  if (!conflict.error) assert.deepEqual(conflict.rows,saved);
  await other.close();
  await tab.evaluate(()=>window.probe.terminate());
  assert.deepEqual((await run(tab,a,'uncommitted','open transaction')).rows,[{note:'Uncommitted change'}]);
  await tab.evaluate(()=>window.probe.terminate());
  assert.deepEqual((await run(tab,a,'read','after interrupted edit')).rows,saved);
  console.log('Module bytes',result.sizes);
} finally {
  writeFileSync(out+'/web.json',JSON.stringify(result,null,2));
  await browser.close();
  for (const server of servers)server.close();
}
