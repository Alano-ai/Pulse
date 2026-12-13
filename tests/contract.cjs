// Check the live server against the subset of OpenAPI keywords used by Pulse.
// Only field paths appear in failures. Never print the machine's session data.
'use strict';
const spec = require('../docs/openapi.json');
const assert = require('node:assert/strict');
const http = require('node:http');
const port = Number(process.argv[2] || 49732);
assert.ok(Number.isInteger(port) && port >= 1024 && port <= 65535);
const token = process.env.PULSE_EXPORT_TOKEN;
const auth = token ? {Authorization: 'Bearer '+token} : {'X-Pulse':'1'};
function check(value, schema, path) {
  if (schema.$ref) return check(value, spec.components.schemas[schema.$ref.split('/').pop()], path);
  const types = [schema.type].flat();
  const type = value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value;
  assert.ok(types.includes(type) || (types.includes('integer') && Number.isSafeInteger(value)),path+' type');
  if (type === 'null') return;
  if (type === 'object') {
    for (const k of schema.required) assert.ok(Object.hasOwn(value,k), path+'.'+k+' missing');
    for (const k of Object.keys(value)) {
      assert.ok(Object.hasOwn(schema.properties,k),path+' unexpected property');
      check(value[k],schema.properties[k],path+'.'+k);
    }
  }
  if (type === 'array') value.forEach(v=>check(v,schema.items,path+'[]'));
  if (schema.pattern) assert.ok(new RegExp(schema.pattern).test(value),path+' pattern');
  if (schema.enum) assert.ok(schema.enum.includes(value),path+' enum');
  if ('const' in schema) assert.ok(value===schema.const,path+' constant');
  if ('minimum' in schema) assert.ok(value>=schema.minimum,path+' minimum');
  if ('maximum' in schema) assert.ok(value<=schema.maximum,path+' maximum');
}
function get(path,headers={},status=200) {
  return new Promise((resolve,reject)=>{
    const req=http.get({host:'127.0.0.1',port,path,headers,agent:false},res=>{
      let data='';
      res.setEncoding('utf8');
      res.on('data',s=>data+=s);
      res.on('error',reject);
      res.on('end',()=>{
        try {
          assert.equal(res.statusCode,status,path+' HTTP status');
          assert.equal(res.headers['cache-control'],'no-store');
          assert.equal(res.headers['access-control-allow-origin'],undefined);
          if(status===200 && path.startsWith('/api/v1/')) {
            assert.ok(res.headers['content-type'].startsWith('application/json'));
            let obj;
            try { obj=JSON.parse(data); } catch { throw Error(path+' invalid JSON'); }
            check(obj,spec.paths[path].get.responses['200'].content['application/json'].schema,path);
            resolve(obj);
          } else {
            if(path==='/metrics' && status===200) assert.match(res.headers['content-type'],/^text\/plain; version=0\.0\.4/);
            resolve(data);
          }
        } catch(e) {reject(e);}
      });
    });
    req.setTimeout(5000,()=>req.destroy(Error('local timeout')));
    req.on('error',reject);
  });
}
async function main(){
  const path='/api/v1/snapshot';
  await get(path,{},403);
  await get(path,{...auth,Origin:'https://example.invalid'},403);
  await get(path,{...auth,Host:'example.invalid'},403);
  await get('/metrics',{'Sec-Fetch-Site':'cross-site',...auth},403);
  await get('/api/v1/unknown',auth,404);
  if (token) {
    await get('/api/live',auth,404);
    await get('/',auth,404);
    await get('/metrics',{},403);
    await get(path,{'X-Pulse':'1'},403);
    await get(path,{Authorization:'Bearer definitely-not-the-token'},403);
  }
  const frame=await get(path,auth);
  await get('/api/v1/sessions',auth);
  await get('/api/v1/gpus',auth);
  const ids=new Set(frame.gpus.map(g=>g.id));
  assert.equal(ids.size,frame.gpus.length);
  assert.equal(new Set(frame.sessions.map(s=>s.key)).size,frame.sessions.length);
  for(const s of frame.sessions){
    assert.equal(new Set(s.gpus.map(g=>g.id)).size,s.gpus.length);
    for(const g of s.gpus) assert.ok(ids.has(g.id));
    if(!s.matched_processes) assert.ok(!s.gpus.length && s.cpu_percent===null && s.working_set_bytes===null);
  }
  const metrics=await get('/metrics',token?auth:{});
  assert.ok(metrics.endsWith('\n'));
  const series=new Set(),types=new Set();
  for(const line of metrics.trimEnd().split('\n')){
    if(line.startsWith('# HELP ')) continue;
    if(line.startsWith('# TYPE ')){
      const parsed=/^# TYPE (pulse_[a-z_]+) gauge$/.exec(line);
      assert.ok(parsed && !types.has(parsed[1]));
      types.add(parsed[1]);
      continue;
    }
    const parts=/^((pulse_[a-z_]+)(?:\{(?:gpu_id="[0-9a-f]{16}"|status="(?:running|waiting|completed|interrupted|failed|stale|unknown)")\})?) (\d+(?:\.\d+)?)$/.exec(line);
    assert.ok(parts && types.has(parts[2]) && !series.has(parts[1]),'unexpected metric or label');
    if(parts[2].endsWith('_ratio')) assert.ok(Number(parts[3])<=1);
    series.add(parts[1]);
  }
  assert.ok(series.has('pulse_provider_up') && series.has('pulse_gpu_adapters'));
  console.log('PASS | OpenAPI fields, per-GPU references, labels, access checks | '+(token?'protected export':'dashboard'));
}
main().catch(e=>{console.error(e.message);process.exitCode=1;});
