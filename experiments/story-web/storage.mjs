// Probe just the persistence boundary of a saved comparison. All I/O is
// inside a dedicated worker. This schema is local to the disposable test.
import init from './index.mjs';
import {WASI} from './wasi/index.js';

async function queries(db) {
  const wasi = new WASI([],[],[]);
  const decoder = new TextDecoder();
  const viewer = {
    scalar(ptr,len) {
      const sql = decoder.decode(new Uint8Array(instance.exports.memory.buffer,ptr,len));
      return db.selectValue(sql);
    },
  };
  const {instance} = await WebAssembly.instantiateStreaming(fetch('./wasi.wasm'),
    {wasi_snapshot_preview1:wasi.wasiImport,viewer});
  wasi.initialize(instance);
  return instance.exports;
}

self.onmessage = async ({data: action}) => {
  try {
    if (action === 'rust') {
      const {instance} = await WebAssembly.instantiateStreaming(fetch('./query.wasm'),{viewer:{scalar(){throw Error('clock available, needs a DB');}}});
      const report={action};
      for (const key of ['clock','subscribe']) {
        try {report[key]=instance.exports[key]();}
        catch(e) {report[key]=String(e);}
      }
      postMessage(report);
      return;
    }
    const start = performance.now();
    const sqlite = await init();
    const pool = await sqlite.installOpfsSAHPoolVfs({directory:'/whit-stories-test'});
    const db = new pool.OpfsSAHPoolDb('/review.sqlite3');
    db.exec('CREATE TABLE IF NOT EXISTS reviews(story TEXT PRIMARY KEY, note TEXT NOT NULL)');
    const counts=[];
    if (action === 'pin') {
      const query = await queries(db);
      counts.push(query.subscribe());
      db.exec("INSERT INTO reviews VALUES('position-pad', 'Compare the numeric readout')");
      counts.push(query.refresh());
    }
    if (action === 'uncommitted') {
      db.exec("BEGIN IMMEDIATE; UPDATE reviews SET note='Uncommitted change'");
    }
    const rows = db.selectObjects("SELECT note FROM reviews WHERE story='position-pad'");
    const elapsedMs = performance.now()-start;
    if (action !== 'uncommitted' && action !== 'hold') {
      db.close();
      await pool.pauseVfs();
    }
    postMessage({action, rows, counts, elapsedMs, version:sqlite.version.libVersion});
  } catch (e) {
    postMessage({action, error:String(e)});
  }
};
