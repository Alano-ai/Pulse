// Run with node --test tests/ui.test.cjs. No browser, packages or real sessions.
const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const script=fs.readFileSync(path.join(__dirname,'../web/app.js'),'utf8');

// Only model the surface used by the adapter controls and graphs. Keep the actual
// sampling, selection, aggregation and chart rendering code unchanged.
function createUI(){
 const nodes=new Map();
 function node(id=''){
  const children=[],selectors=new Map(),attrs={};
  return {
   id,children,attrs,dataset:{},style:{setProperty(){}},classList:{toggle(){}},
   setAttribute(k,v){attrs[k]=String(v)},
   addEventListener(){},matches(){return false},closest(){return this},
   querySelector(selector){
    if(!selectors.has(selector))selectors.set(selector,node());
    return selectors.get(selector);
   },
   set innerHTML(html){
    this.html=html;
    if(id==='devices'){
     children.splice(0,children.length,...Array.from(html.matchAll(/<button /g),()=>node()));
    }else if(id.startsWith('chart')){
     const g=this.querySelector('g');
     g.children.splice(0,g.children.length,node(),node(),node());
     this.lastElementChild=node();
    }
   },
   get innerHTML(){return this.html}
  };
 }
 function byId(id){if(!nodes.has(id))nodes.set(id,node(id));return nodes.get(id)}
 const context=vm.createContext({
  document:{getElementById:byId,documentElement:node(),querySelectorAll:()=>[],addEventListener(){}},
  window:{addEventListener(){}},setInterval(){},fetch:()=>new Promise(()=>{}),AbortSignal,
 });
 vm.runInContext(script+String.raw`
 globalThis.ui={
   update(payload){receive(payload);derive();renderCards();renderRing()},
   choose(id){state.device=id;project();derive();renderCards();renderRing()},
   memory(){state.plot='memory';renderCards()},
   focus(){state.focus={kind:'thread',id:'t'};buildActivity('t')},
   range(n){state.range=n;renderCards()},move(x){hover=x;cardDefs.forEach(updateCursor)},
   inspect(){return {device:state.device,metric:ringMetric(),columns:visibleKeys(),
      display:current.cards.map(g=>g.display),cards:cardDefs.map(d=>d.label),
      series:cardDefs.at(-1).plot.data,history:activity.t,
      thread:threads[0],summary:summary(threads[0].ps,'t'),details:adapterRows(threads[0].ps)}}
 };
 `,context);
 return {...context.ui,byId};
}

const gpu=(id,usage,pci='',shared=false)=>({
 id,pci,usage,name:shared?'Integrated':'Matching card',vendorId:shared?0x8086:0x10de,
 total:shared?128:8192,sharedTotal:16384,used:usage*2,shared:usage*3
});
const a=gpu('00010000',10,'01:00.0'),b=gpu('00020000',30,'02:00.0');
const c=gpu('00030000',40),d=gpu('00040000',80),i=gpu('00050000',50,'',true);
function frame(t,cards,epoch=1){
 const map=Object.fromEntries(cards.map(g=>[g.id,[g.usage,g.used,g.shared]]));
 const sample={now:{time:t,cpu:12,ram:4096},ramTotal:8192,cores:8,cpuName:'CPU',cards:cards.map(x=>({...x})),
  sessions:[{id:'t',title:'test',status:'running'}],
  processes:[{pid:7,born:10,name:'worker',owner:'t',cpu:6,ram:128,cards:map}]};
 return {epoch,sample,points:[[t,12,4096,map,{t:[6,128,map]}]]};
}
test('Same model labels use unique PCI addresses or distinguishing ID suffixes',()=>{
 const ui=createUI();
 ui.update(frame(1000,[a,b,c,d]));
 const result=ui.inspect();
 assert.equal(new Set(result.display).size,4);
 assert.match(result.display[0],/01:00.0/);
 assert.match(result.display[1],/02:00.0/);
 assert.match(result.display[2],/#30000/);
 assert.match(result.display[3],/#40000/);
 assert.match(result.details,/GPU 3/);
 assert.deepEqual(ui.byId('devices').children.map(e=>e.querySelector('strong').textContent),
    ['10.0%','30.0%','40.0%','80.0%']);
 assert.equal(ui.byId('devices').children[0].attrs['aria-pressed'],'true');
});

test('Reorder, removal and reconnect keep GPU history keyed by adapter ID',()=>{
 const ui=createUI();
 ui.update(frame(1000,[a,b,i,d]));
 ui.choose(b.id);ui.focus();
 ui.update(frame(2000,[d,b,a,i]));
 let result=ui.inspect();
 assert.equal(result.device,b.id);assert.equal(result.thread.vram,60);
 assert.deepEqual([...result.cards],['CPU','内存','GPU 1']);
 assert.deepEqual([...result.series],[30,30]);
 ui.update(frame(3000,[d,a,i]));
 result=ui.inspect();
 assert.equal(result.device,a.id);assert.equal(result.thread.gpu,10);
 assert.deepEqual(Array.from(result.history,p=>p.gpu),[10,10,10]);
 ui.update(frame(4000,[b,a,i,d]));ui.choose(b.id);
 assert.deepEqual([...ui.inspect().series],[30,30,null,30]);
 ui.choose(i.id);ui.memory();result=ui.inspect();
 assert.equal(result.thread.vram,150);
 assert.deepEqual([...result.series],[150,150,150,150]);
 assert.deepEqual(Array.from(result.history,p=>p.vram),[150,150,150,150]);
 ui.update(frame(5000,[b],2));result=ui.inspect();
 assert.deepEqual([...result.cards],['CPU','内存','GPU 0']);
 assert.deepEqual([...result.series],[60]);
 assert.equal(result.history.length,1);
});

test('Zero adapters fall back to memory and CPU, without stale GPU data',()=>{
 const ui=createUI();
 ui.update(frame(1000,[a,b]));ui.choose(b.id);ui.focus();
 ui.update(frame(2000,[]));
 const result=ui.inspect();
 assert.equal(result.device,null);assert.equal(result.metric,'ram');
 assert.deepEqual([...result.columns],['cpu','ram']);
 assert.deepEqual([...result.cards],['CPU','内存']);
 assert.equal(result.thread.vram,null);assert.equal(result.thread.gpu,null);
 assert.equal(result.details,'');assert.doesNotMatch(result.summary,/GPU|显存/);
 assert.equal(ui.byId('charts').hidden,true);
 assert.equal(ui.byId('devices').hidden,true);
 ui.update(frame(3000,[i]));
 assert.equal(ui.inspect().metric,'vram');
 assert.deepEqual([...ui.inspect().series],[null,null,50]);
});

test('Hover only moves the cursor, without rebuilding a 601-point graph',()=>{
 const ui=createUI();
 const f=frame(601000,[a,b]);
 f.points=Array.from({length:601},(_,j)=>[(j+1)*1000,12,4096,f.points[0][3],{}]);
 ui.update(f);ui.range(600);
 assert.equal(ui.inspect().series.length,601);
 const graph=ui.byId('chartgpu0'),tip=graph.lastElementChild;
 ui.move(.5);
 assert.equal(graph.lastElementChild,tip);assert.equal(tip.hidden,false);
 assert.match(tip.textContent,/10\.0%/);
 ui.move(null);assert.equal(tip.hidden,true);
});
