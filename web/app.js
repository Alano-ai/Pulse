'use strict';
const $=id=>document.getElementById(id);
const icons={
  layers:'M3 7l9-4.5L21 7l-9 4.5z M3 12l9 4.5 9-4.5M3 17l9 4.5 9-4.5',
  cpu:'M5 5h14v14H5z M9 9h6v6H9z M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3',
  gpu:'M2 5h19v13H2z M5 18v2h11v-2 M11 11.5a3 3 0 1 1-6 0 3 3 0 1 1 6 0 M15 9h3m-3 5h3',
  ram:'M2 6h20v11H2z M6 10v3m4-3v3m4-3v3m4-3v3 M5 17v2m4-2v2m6-2v2m4-2v2',
  vram:'M12 2l9 5v10l-9 5-9-5V7z M3 7l9 5 9-5M12 12v10M7.5 4.5l9 5',
  search:'M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 1 1 13 0M15.5 15.5L21 21',
  info:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 11v5M12 7v.3',
  pause:'M8 5v14m8-14v14',play:'M7 4l12 8-12 8z',close:'M6 6l12 12M18 6L6 18',
  down:'M6 9l6 6 6-6',up:'M6 15l6-6 6 6',arr:'M9 6l6 6-6 6',sort:'M8 9l4-4 4 4M8 15l4 4 4-4',
  folder:'M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM3 10h18',
  term:'M4 5h16v14H4zM8 9l3 3-3 3m5 0h3',pulse:'M2 12h5l3-8 4 16 3-8h5',
  chat:'M5 4h14q2 0 2 2v10q0 2-2 2h-9l-5 3v-3q-2 0-2-2V6q0-2 2-2zM8 9h8M8 13h5',
  copy:'M8 8h12v12H8z M4 15V4h11',server:'M3 4h18v6H3zM3 14h18v6H3zM6 7h1m-1 10h1'
};
const icon=(name,extra='')=>`<svg class="ico ${extra}" viewBox="0 0 24 24" aria-hidden="true"><path d="${icons[name]}"/></svg>`;
document.querySelectorAll('[data-i]').forEach(i=>i.innerHTML=icon(i.dataset.i));
const esc=s=>String(s??'').replace(/[&<>"']/g,x=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[x]));
const state={plot:'usage',device:null,view:'threads',filter:'all',query:'',range:60,metric:'vram',sort:'',desc:true,paused:false,focus:null};
let current,history=[],activity={},threads=[],processes=[],lookup,hover=null,connected=false;
const colors=['#79f2c1','#af98ff','#71baff','#ffb875','#f691bc','#96d5ec'];
const keys=['cpu','gpu','ram','vram'];
const visibleKeys=()=>selected?keys:['cpu','ram'];
function markup(el,html){
 if(el._markup!==html){el.innerHTML=html;el._markup=html}
}
const labels={cpu:'CPU',gpu:'GPU',ram:'内存',vram:'显存',tokens:'Tokens',io:'I/O',name:'对话名称',time:'更新时间'};
const statuses={running:['运行中','#79f2c1'],waiting:['待确认','#ffd180'],completed:['已完成','#96a6b9'],interrupted:['已中断','#f6b575'],failed:['失败','#ff858e'],unknown:['未知','#94a0b1'],stale:['无更新','#ffbd80']};
const active=s=>['running','waiting'].includes(s.status);
const swatches=new Map();
const attention=s=>['waiting','interrupted','failed','stale'].includes(s.status);
const clockFormat=new Intl.DateTimeFormat('zh-CN',{hour12:false,hour:'2-digit',minute:'2-digit',second:'2-digit'});
const clock=ms=>clockFormat.format(ms);
const when=ms=>ms?new Date(ms).toLocaleString('zh-CN',{hour12:false}):'—';
function relative(ms){
 if(!ms)return '—';
 const s=Math.max(0,(current.now.time-ms)/1000);
 return s<60?'刚刚':s<3600?Math.floor(s/60)+' 分钟前':s<86400?Math.floor(s/3600)+' 小时前':Math.floor(s/86400)+' 天前';
}
function duration(ms){
 if(ms==null||ms<0)return '—';
 const s=Math.floor(ms/1000),h=Math.floor(s/3600),m=Math.floor(s%3600/60);
 return h?`${h} 小时 ${m} 分钟`:m?`${m} 分 ${s%60} 秒`:`${s} 秒`;
}
const compact=v=>v==null?'—':v>=1e9?(v/1e9).toFixed(1)+'B':v>=1e6?(v/1e6).toFixed(1)+'M':v>=1000?(v/1000).toFixed(1)+'K':String(v);
const amount=(v,k)=>v==null?'—':k==='tokens'?compact(v):k==='io'?(v<0.01&&v>0?'<0.01':v.toFixed(2))+' MiB/s':k==='ram'||k==='vram'?
 (v>=1024?(v/1024).toFixed(1)+' GiB':(v>0&&v<1?'<1':Math.round(v))+' MiB'):(v>0&&v<0.1?'<0.1':v.toFixed(1))+'%';
const maxOf=k=>k==='ram'?current.ramTotal:k==='vram'?current.vramTotal:100;
function sum(rows,k) {
 const values=rows.map(p=>p[k]).filter(Number.isFinite);
 if(!values.length)return null;
 // Peak of the busiest engine per PID. Rates from parallel engines cannot be added.
 if(k==='gpu')return Math.max(...values);
 const n=values.reduce((a,b)=>a+b,0);
 return k==='cpu'?Math.min(100,n):n;
}
function aggregate(rows){return Object.fromEntries([...keys,'io'].map(k=>[k,sum(rows,k)]))}
function badge(s){
 const [label,c]=statuses[s.status]||statuses.unknown;
 return `<span class="status ${active(s)?'run':''}" style="--s:${c}"><b class="dot"></b>${label}</span>`;
}
function derive(){
 processes=current.processes;
 const byOwner=new Map(),byParent=new Map();
 function add(map,id,item){
  if(!id)return;
  if(!map.has(id))map.set(id,[]);
  map.get(id).push(item);
 }
 for(const p of processes)add(byOwner,p.owner,p);
 for(const a of current.sessions)if(a.isAgent)add(byParent,a.parentId,a);
 threads=current.sessions.filter(t=>!t.isAgent).map(s=>{
  const ps=byOwner.get(s.id)||[],children=byParent.get(s.id)||[];
  return {...s,...aggregate(ps),ps,children,name:s.title,time:s.updatedMs,live:active(s)||children.some(active)};
 });
 // Keep color identity stable between samples even when activity dates change.
 threads.sort((a,b)=>Number(b.live||!!b.ps.length)-Number(a.live||!!a.ps.length)||
   (b.vram??0)-(a.vram??0)||Number(b.live)-Number(a.live)||Number(!!b.ps.length)-Number(!!a.ps.length)||b.time-a.time);
 for(const s of threads.filter(t=>t.live||t.ps.length)){
  if(!swatches.has(s.id))swatches.set(s.id,colors[swatches.size%colors.length]);
  s.color=swatches.get(s.id);
 }
 lookup=new Map(threads.map(s=>[s.id,s]));
 processes=processes.map(p=>({...p,name:p.name+'.exe',key:p.pid+'-'+p.born,session:lookup.get(p.owner),time:p.born}));
}

const palette=['#b49aff','#ffc076','#f691bc','#80c9db','#bbe27a'];
const adapterColor=i=>palette[i%palette.length];
const isShared=g=>g!=null&&(g.total??0)<=512&&g.sharedTotal>0;
const cap=g=>isShared(g)?g.sharedTotal:g?.total;
const used=g=>isShared(g)?g.shared:g?.used;
const memKey=g=>isShared(g)?2:1;
const memName=g=>isShared(g)?'共享显存':'专用显存';
const cleanName=s=>s.replace(/\((R|TM)\)/gi,'').replace(/\s*\(\d+GB\)$/i,'').trim();
const slotsById=new Map();
const gpuLabel=g=>'GPU '+slotsById.get(g.id);
const gpuColor=g=>adapterColor(slotsById.get(g.id));
// Ordinals are for display only. The same LUID drives current values, history
// and the selector, including when the OS changes adapter enumeration order.
function arrange(cards){
 const groups=new Map();
 for(const g of cards){
  if(!slotsById.has(g.id))slotsById.set(g.id,slotsById.size);
  const key=cleanName(g.name).toLowerCase();
  if(!groups.has(key))groups.set(key,[]);
  groups.get(key).push(g);
 }
 for(const group of groups.values()){
  for(const g of group){
   const pci=g.pci&&group.filter(o=>o.pci===g.pci).length===1?g.pci:'';
   let n=4;
   while(n<g.id.length&&group.some(o=>o!==g&&o.id.slice(-n)===g.id.slice(-n)))n++;
   g.ident=pci||'#'+g.id.slice(-n);
   g.display=(group.length>1?g.ident+' · ':'')+cleanName(g.name);
  }
 }
 return cards.sort((a,b)=>slotsById.get(a.id)-slotsById.get(b.id));
}
let source=null,epoch=0,points=[],cardSignature='',cardDefs=[],selected=null;
const seenPoints=()=>points.length?points.at(-1)[0]:0;
function receive(payload){
 if(epoch!==payload.epoch){epoch=payload.epoch;points=[];swatches.clear();slotsById.clear();cardSignature=''}
 for(const p of payload.points)if(p[0]>seenPoints())points.push(p);
 const t=payload.sample.now.time;
 while(points.length&&(points[0][0]<t-600000||points.length>601))points.shift();
 source=payload.sample;
 source.cards=arrange(source.cards);
 const name=source.brand||'Pulse';
 if($('brand').textContent!==name){$('brand').textContent=name;document.title=name+' · 实时监控'}
 project();
}
function project(){
 if(!source)return;
 const cards=source.cards;
 selected=cards.find(g=>g.id===state.device)||cards[0]||null;
 state.device=selected?.id??null;
 const id=state.device,idx=memKey(selected);
 document.documentElement.style.setProperty('--adapter',selected?gpuColor(selected):palette[0]);
 document.documentElement.classList.toggle('no-gpu',!selected);
 labels.gpu=selected?gpuLabel(selected):'GPU';
 labels.vram=selected?memName(selected):'显存';
 if(!selected&&['gpu','vram'].includes(state.sort))state.sort='';
 const projectValues=m=>({gpu:selected?m?.[id]?.[0]??null:null,vram:selected?m?.[id]?.[idx]??null:null});
 current={...source,now:{...source.now,gpu:selected?.usage??null,vram:used(selected)??null},
  vramTotal:cap(selected),gpuName:selected?.name||'',gpuPartial:selected?.partial,
  processes:source.processes.map(p=>({...p,...projectValues(p.cards)}))};
 history=points;
 if(state.focus?.kind==='thread')buildActivity(state.focus.id);
 const gpuButton=$('resource').querySelector('[data-metric="vram"]');
 gpuButton.hidden=!selected;
 if(selected){
  gpuButton.textContent=labels.gpu;
  gpuButton.title=selected.display+' · '+labels.vram;
 }
 select('#resource','metric',ringMetric());
}
function ringMetric(){return !selected&&state.metric==='vram'?'ram':state.metric}
function buildActivity(id){
 activity=Object.create(null);
 if(!id||id==='shared')return;
 const key=selected?.id,slot=memKey(selected);
 activity[id]=points.filter(p=>p[4][id]).map(p=>{
  const row=p[4][id],g=row[2][key];
  return {time:p[0],cpu:row[0],ram:row[1],gpu:g?.[0]??null,vram:g?.[slot]??null};
 });
}
function initCards(){
 if(!source)return;
 const picker=$('devices'),compact=source.cards.length>2;
 const signature=JSON.stringify([source.cards.map(g=>[g.id,g.display,g.ident]),compact?state.device:null]);
 if(cardDefs.length&&signature===cardSignature)return;
 cardSignature=signature;
 picker.hidden=!compact;
 if(compact){
  markup(picker,source.cards.map(g=>`<button type="button" data-device="${esc(g.id)}" style="--tone:${gpuColor(g)}">
    <span class="device-name"><b>${gpuLabel(g)}</b><strong></strong></span>
    <span class="ellipsis">${esc(g.display)}</span><span class="meter"><b></b></span>
  </button>`).join(''));
 }
 const visible=compact?[selected]:source.cards;
 cardDefs=[{k:'cpu',icon:'cpu',label:'CPU',tone:colors[0]},{k:'ram',icon:'ram',label:'内存',tone:colors[2]},
   ...visible.map(g=>({k:'gpu'+slotsById.get(g.id),icon:'gpu',id:g.id,label:gpuLabel(g),tone:gpuColor(g)}))];
 $('charts').hidden=!source.cards.length;
 $('cards').classList.toggle('single-device',visible.length===1);
 $('cards').style.setProperty('--count',cardDefs.length);
 $('cards').innerHTML=cardDefs.map(d=>{
   const clickable=d.id&&visible.length>1;
   const tag=clickable?'button':'article';
   const attrs=clickable?`type="button" data-device="${esc(d.id)}"`:'';
   return `<${tag} class="metric" ${attrs} style="--tone:${d.tone}">
    <span class="metric-top"><i>${icon(d.icon)}</i>${d.label}${clickable?'<b class="check"></b>':''}<small id="chip${d.k}"></small></span>
    <span class="metric-val" id="value${d.k}">—</span><span id="sub${d.k}" class="sub"></span>
    <span class="chart" id="chart${d.k}" data-key="${d.k}"></span>
    <span class="statline"><span id="detail${d.k}"></span><strong id="amount${d.k}"></strong></span>
   </${tag}>`;
 }).join('');
}
function renderCards(){
 if(!current)return;
 initCards();
 const {now,ramTotal}=current;
 const rows=points.filter(r=>now.time-r[0]<=state.range*1000+150);
 const picker=$('devices');
 if(!picker.hidden)current.cards.forEach((g,i)=>{
  const button=picker.children[i];
  button.setAttribute('aria-pressed',g.id===state.device);
  button.querySelector('strong').textContent=amount(g.usage,'gpu');
  button.querySelector('.meter b').style.width=Math.max(0,Math.min(100,g.usage??0))+'%';
  button.title=g.display+' · '+memName(g)+' '+amount(used(g),'vram')+' / '+amount(cap(g),'vram');
 });
 // Measure in a single pass before mutating any charts.
 for(const d of cardDefs){
  const el=$('chart'+d.k);
  d.width=el.clientWidth||300;d.height=el.clientHeight||50;
 }
 for(const d of cardDefs){
  const k=d.k,g=d.id?current.cards.find(c=>c.id===d.id):null;
  const ram=k==='ram',plotMemory=g&&state.plot==='memory',memory=ram||plotMemory;
  const v=g?(plotMemory?used(g):g.usage):now[k],max=ram?ramTotal:plotMemory?cap(g):100;
  const unit=memory?(v!=null&&v<1024?'MiB':'GiB'):'%';
  const num=v==null?'—':unit==='GiB'?(v/1024).toFixed(1):unit==='MiB'?Math.round(v):v.toFixed(1);
  markup($('value'+k),v==null?'—':num+`<small>${unit}</small>`);
  let chip,sub,description,amountText;
  if(g){
   const card=$('value'+k).closest('.metric');
   if(card.matches('button')){
    card.setAttribute('aria-pressed',g.id===state.device);
    card.classList.toggle('chosen',g.id===state.device);
   }
   const sensors=[g.temp!=null?Math.round(g.temp)+'°C':'',g.power!=null?Math.round(g.power)+' W':''].filter(Boolean).join(' · ');
   chip=g.physicalCount>1?g.physicalCount+' 卡互联':sensors||(isShared(g)?'共享内存':'');
   sub=g.display;
   description=plotMemory?'GPU 利用率':memName(g);
   amountText=plotMemory?amount(g.usage,'gpu'):amount(used(g),'vram')+(cap(g)?' / '+amount(cap(g),'vram'):'');
   card.title=[g.name+' · '+g.ident, '专用 '+amount(g.used,'vram')+' / '+amount(g.total,'vram'), '共享 '+amount(g.shared,'vram')+' / '+amount(g.sharedTotal,'vram'),card.matches('button')?'点击切换对话和进程统计':''].filter(Boolean).join('\n');
  }else{
   chip=ram?(v!=null&&max?(100*v/max).toFixed(0)+'%':''):current.cores+' 线程';
   sub=ram&&ramTotal?`共 ${(ramTotal/1024).toFixed(1)} GiB · 可用 ${v==null?'—':(Math.max(0,ramTotal-v)/1024).toFixed(1)+' GiB'}`:ram?'物理内存':current.cpuName;
   description='对话进程';amountText=amount(sum(processes.filter(p=>p.owner),k),k);
  }
  $('sub'+k).textContent=sub;$('sub'+k).title=sub;
  $('chip'+k).textContent=chip;
  $('detail'+k).textContent=description;
  $('amount'+k).textContent=amountText;
  const series=rows.map(row=>g?row[3][g.id]?.[plotMemory?memKey(g):0]??null:row[ram?2:1]);
  chart(d,rows,series,memory,max);
 }
}
function chart(d,rows,data,memory,max){
 const k=d.k,color=d.tone,slots=rows.length;
 const chart=$('chart'+k);
 const w=d.width,h=d.height;
 const finite=data.filter(Number.isFinite);
 const minValue=finite.length?Math.min(...finite):0,maxValue=finite.length?Math.max(...finite):0;
 const spread=maxValue-minValue;
 const mid=(maxValue+minValue)/2;
 const span=Math.max(spread*1.32,(max||100)*(memory ? .035 : .16));
 const low=Math.max(0,Math.min(mid-span/2,(max||Infinity)-span));
 const high=Math.max(low+span,maxValue);
 const elapsed=Math.max(1,(rows.at(-1)?.[0]||0)-(rows[0]?.[0]||0));
 const x=i=>slots<2?w-8:5+(w-13)*(rows[i][0]-rows[0][0])/elapsed;
 const y=v=>Math.max(4,Math.min(h-6,5+(h-13)*(1-(v-low)/(high-low))));
 let svg=`<svg viewBox="0 0 ${w} ${h}" aria-hidden="true"><defs><linearGradient id="fill-${k}" x1="0" y1="0" x2="0" y2="1"><stop stop-color="${color}" stop-opacity=".32"/><stop offset="1" stop-color="${color}" stop-opacity=".02"/></linearGradient></defs>`;
 let path='',first=0,last=0;
 function flush(){
  if(!path)return;
  svg+=`<path d="${path}V${h}H${first}Z" fill="url(#fill-${k})"/><path d="${path}" fill="none" stroke="${color}" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round"/>`;
  path='';
 }
 for(let j=1;j<=3;j++)svg+=`<path d="M0 ${h*j/4}h${w}" stroke="#869bb2" stroke-opacity=".13" stroke-dasharray="2 4"/>`;
 data.forEach((v,i)=>{
   const t=rows[i][0];
   if(v==null||t-last>2500)flush();
   if(v==null)return;
   last=t;
   const coord=x(i).toFixed(1);
   if(!path)first=coord;
   path+=(path?'L':'M')+coord+','+y(v).toFixed(1);
 });
 flush();
 chart.innerHTML=svg+`<g><path d="M0 0v${h}" stroke="${color}" opacity=".65" stroke-dasharray="3 3"/><circle r="6" fill="${color}" opacity=".14"/><circle r="3" fill="${color}" stroke="#111820"/></g></svg><span class="tip" hidden></span>`;
 d.plot={rows,data,memory,x,y,cursor:chart.querySelector('g'),tip:chart.lastElementChild};
 updateCursor(d);
}
function updateCursor(d){
 if(!d.plot)return;
 const {rows,data,memory,x,y,cursor,tip}=d.plot;
 let idx=rows.length-1;
 if(hover!=null&&idx>0){
  const t=rows[0][0]+hover*(rows[idx][0]-rows[0][0]);
  let lo=0,hi=idx;
  while(lo<hi){const mid=(lo+hi)>>1;if(rows[mid][0]<t)lo=mid+1;else hi=mid}
  idx=lo&&t-rows[lo-1][0]<rows[lo][0]-t?lo-1:lo;
 }
 if(d.plot.idx===idx&&d.plot.hovering===(hover!=null))return;
 d.plot.idx=idx;d.plot.hovering=hover!=null;
 const valid=idx>=0&&Number.isFinite(data[idx]);
 cursor.style.display=valid?'':'none';
 tip.hidden=!valid||hover==null;
 if(!valid)return;
 const cx=x(idx),cy=y(data[idx]);
 cursor.setAttribute('transform',`translate(${cx} 0)`);
 cursor.children[0].style.display=hover==null?'none':'';
 cursor.children[1].setAttribute('cy',cy);cursor.children[2].setAttribute('cy',cy);
 if(!tip.hidden){
  tip.style.left=cx>d.width/2?'auto':'7px';tip.style.right=cx>d.width/2?'7px':'auto';
  tip.textContent=clock(rows[idx][0])+' · '+amount(data[idx],memory?'ram':'gpu');
 }
}
function adapterRows(ps){
 if(!current.cards.length)return '';
 return '<h3>各显卡占用</h3>'+current.cards.map(g=>{
  const data=ps.map(p=>p.cards[g.id]).filter(Boolean).map(a=>({gpu:a[0],dedicated:a[1],shared:a[2]}));
  return `<div class="proc adapter"><div class="sidehead"><strong class="ellipsis" title="${esc(g.name+' · '+g.ident)}">${esc(g.display)}</strong><span style="color:${gpuColor(g)}">${gpuLabel(g)}</span></div><div class="meta"><span>负载 ${amount(sum(data,'gpu'),'gpu')}</span><span>专用 ${amount(sum(data,'dedicated'),'vram')}</span><span>共享 ${amount(sum(data,'shared'),'vram')}</span></div></div>`;
 }).join('');
}


function metric(v,k,meter=true){
 if(!Number.isFinite(v))return '<span class="number nobar">—</span>';
 const max=maxOf(k),ratio=max?Math.min(100,100*v/max):0;
 const val=amount(v,k).replace(/( MiB\/s| GiB| MiB|%)$/, '<small>$1</small>');
 return `<span class="number">${val}</span>`+(meter&&keys.includes(k)&&max?`<span class="meter" style="--tone:${colors[keys.indexOf(k)]}"><b style="width:${v?Math.max(2,ratio):0}%"></b></span>`:'');
}
function renderList(){
 const isThread=state.view==='threads';
 const source=isThread?threads:processes;
 const filters=isThread?
  [['all','全部',()=>true],['live','工作中',s=>s.live],['linked','有进程',s=>!!s.ps.length],['attention','需关注',s=>attention(s)||s.children.some(attention)]]:
  [['all','全部',()=>true],['linked','已归属',p=>!!p.owner],['common','共享与未归属',p=>!p.owner]];
 const filterButtons=filters.map(([id,label,test])=>`<button data-filter="${id}" class="${state.filter===id?'on':''}" aria-pressed="${state.filter===id}">${label}<small>${source.filter(test).length}</small></button>`).join('');
 markup($('filters'),filterButtons);
 const query=state.query.toLowerCase().trim();
 const test=filters.find(f=>f[0]===state.filter)[2];
 let rows=source.filter(test).filter(s=>!query||(isThread?[s.title,s.project,s.cwd,s.model,s.id]:[s.name,s.pid,s.session?.title,s.session?.project]).join(' ').toLowerCase().includes(query));
 const sort=state.sort;
 if(sort)rows.sort((a,b)=>{
  const va=a[sort],vb=b[sort];
  if(va==null||vb==null)return (va==null)-(vb==null);
  return (typeof va==='string'?va.localeCompare(vb,'zh-CN'):va-vb)*(state.desc?-1:1);
 });
 else if(!isThread)rows.sort((a,b)=>(b.vram||0)-(a.vram||0)||b.ram-a.ram);
 const cols=[['name',isThread?'对话名称':'进程 / PID'],['',isThread?'工作状态':'所属对话'],...visibleKeys().map(k=>[k,labels[k]]),isThread?['tokens','Tokens']:['io','I/O'],['','']];
 const columns='<tr>'+cols.map(([k,label])=>`<th ${k&&k===sort?'aria-sort="'+(state.desc?'descending':'ascending')+'"':''}>${k?`<button data-sort="${k}" class="${k===sort?'active':''}" title="按${label}排序">${label}${icon(sort===k?(state.desc?'down':'up'):'sort')}</button>`:label}</th>`).join('')+'</tr>';
 markup($('cols'),columns);
 const rowsElm=$('rows');const prev=new Map([...rowsElm.children].map(n=>[n.dataset.open,n]));
 const keep=new Set();rows.forEach((s,i)=>{
  const lit=isThread?s.live||s.ps.length:!!s.owner;
  const tag=isThread?s.id:s.key;
  const detail=isThread?`<span class="ellipsis">${esc(s.project)}</span><span>${relative(s.updatedMs)}</span>`:`<span>PID ${s.pid}</span><span>${relative(s.born)}</span>`;
  const hint=isThread?s.activity||(!s.live&&s.ps.length?'后台进程':s.children.length?'子代理运行中':''):'';
  const name=isThread?s.title:s.name;
  const markup=`<tr tabindex="0" data-open="${esc(tag)}" class="${lit&&i===0?'ahead':''}" aria-label="查看 ${esc(name)}">
   <td><div class="primary"><span class="folder ${lit?'hot':''}" style="--shade:${isThread?s.color:s.session?.color||colors[0]}">${icon(isThread?(lit?'term':'chat'):'cpu')}</span><div class="ellipsis"><span class="ellipsis name" title="${esc(name)}">${esc(name)}</span><div class="meta">${detail}</div></div></div></td>
   <td>${isThread?badge(s)+(hint?`<div class="meta ellipsis">${esc(hint)}${s.children.length?' · '+s.children.length+' 代理':''}</div>`:''):`<span class="ellipsis sub" title="${esc(s.session?.title||'共享与未归属')}">${esc(s.session?.title||'未归属')}</span>`}</td>
   ${visibleKeys().map(k=>`<td title="${k==='gpu'?'最忙引擎或可用的驱动计算负载，部分计算任务可能未被计入':labels[k]} · ${amount(s[k],k)}">${metric(s[k],k)}</td>`).join('')}
   <td title="${isThread?'本对话累计 Tokens '+(s.tokens?.toLocaleString()??'—'):'每秒进程读写量'}">${metric(isThread?s.tokens:s.io,isThread?'tokens':'io',false)}</td>
   <td>${icon('arr','arr')}</td></tr>`;
  const key=String(tag);keep.add(key);
  let node=prev.get(key);
  if(!node||node._markup!==markup){
    const holder=document.createElement('tbody');
    holder.innerHTML=markup;
    const next=holder.firstElementChild;next._markup=markup;
    if(node)node.replaceWith(next);
    node=next;
  }
  if(rowsElm.children[i]!==node)rowsElm.insertBefore(node,rowsElm.children[i]||null);
 });
 for(const [key,node] of prev)if(!keep.has(key))node.remove();
 $('empty').hidden=rows.length>0;
 $('empty').textContent=query?'没有匹配的结果':source.length?'此筛选下暂无记录':'暂未读取到'+(isThread?'对话':'进程');
 $('total').textContent=`${rows.length} / ${source.length} 个${isThread?'对话':'进程'}`;
 $('note').textContent=selected?.physicalCount>1?'多卡共用一个适配器，仅显示设备和容量':current.gpuPartial?'GPU 引擎读数不完整，已隐藏存疑的零值':isThread?'— 表示未关联到进程或缺少读数':selected?'GPU 取该进程最忙引擎或驱动计算负载':'';
}
function renderRing(){
 const k=ringMetric(),limit=maxOf(k),measured=current.now[k],shared=processes.filter(p=>!p.owner);
 const own=sum(processes.filter(p=>p.owner),k)??0,common=sum(shared,k);
 const entries=threads.filter(s=>s[k]>0).sort((a,b)=>b[k]-a[k]);
 const segments=entries.slice(0,4).map(s=>({label:s.title,value:s[k],color:s.color,id:s.id}));
 if(entries.length>4)segments.push({label:'其他对话',value:sum(entries.slice(4),k),color:'#9eaeba'});
 if(common>0)segments.push({label:'共享与未归属',value:common,color:'#71849c',id:'shared'});
 const reserved=k==='vram'&&!isShared(selected)?selected?.reserved??0:0;
 const max=limit&&measured!=null?Math.max(limit,Math.max(own+(common??0),measured)+reserved):0;
 if(max){
  segments.push({label:'系统及未识别用量',value:Math.max(0,measured-own-(common??0)),color:'#3d4a5f'});
  if(reserved)segments.push({label:'驱动预留',value:reserved,color:'#66738b'});
  segments.push({label:'空闲',value:Math.max(0,limit-reserved-Math.max(measured,own+(common??0))),color:'#262f3c'});
 }
 let offset=0;
 const circumference=Math.PI*152;
 const paths=max?segments.map(d=>{
  const size=d.value/max*circumference;
  const gap=Math.min(size*.18,3.8);
  let circle=`<circle cx="100" cy="100" r="76" fill="none" stroke="${d.color}" stroke-width="15" stroke-dasharray="${Math.max(0,size-gap)} ${circumference}" stroke-dashoffset="${-offset}" transform="rotate(-90 100 100)"><title>${esc(d.label)} · ${amount(d.value,k)}</title></circle>`;
  offset+=size;return circle;
 }).join(''):'';
 const defined=processes.some(p=>p[k]!=null)&&(!processes.some(p=>p.owner)||processes.some(p=>p.owner&&p[k]!=null));
 const pct=defined&&limit?Math.min(100,100*own/limit):null;
 $('ring').innerHTML=`<svg viewBox="0 0 200 200" role="img" aria-label="已归属对话占${labels[k]}总量的${pct?.toFixed(1)??'未知'}%"><circle cx="100" cy="100" r="92" fill="none" stroke="#35404d" stroke-width="3" stroke-dasharray="1 5.02"/><circle cx="100" cy="100" r="76" fill="none" stroke="#202733" stroke-width="15"/>${paths}</svg>
  <div class="hole"><strong>${pct==null?'—':pct.toFixed(1)+'%'}</strong><small>${k==='vram'?memName(selected)+'占比':'对话占比'}</small></div>`;
 $('legend').innerHTML=segments.map(s=>{
  const tag=s.id?'button':'div';
  return `<${tag} ${s.id?'data-thread="'+esc(s.id)+'"':''} title="${esc(s.label)}"><b class="dot" style="color:${s.color}"></b><span class="ellipsis">${esc(s.label)}</span><span class="val">${amount(s.value,k)}</span></${tag}>`;
 }).join('')||'<div>暂无可用数据</div>';
 $('shared').innerHTML=`<span class="key">${icon('layers')}共享与未归属<small>${shared.length} 个进程</small>${icon('arr','arr')}</span><span class="kpi"><b><span>CPU</span>${amount(sum(shared,'cpu'),'cpu')}</b><b><span>内存</span>${amount(sum(shared,'ram'),'ram')}</b></span>`;
}
const kv=(a,b)=>`<div class="kv"><span>${a}</span><span>${b}</span></div>`;
const copy=(value,name)=>`<span class="key"><code>${esc(value)}</code><button class="copy" data-copy="${esc(value)}" aria-label="复制${name}" title="复制${name}">${icon('copy')}</button></span>`;
function miniTrend(points,k){
 if(!points?.length)return '';
 const valid=points.filter(p=>Number.isFinite(p[k]));
 if(!valid.length)return '';
 const peak=Math.max(...valid.map(p=>p[k])), start=Math.max(history[0][0],current.now.time-600000);
 const elapsed=Math.max(1,current.now.time-start);
 let path='',prev=0,dots='';
 for(const p of valid){
  const x=(1+158*(p.time-start)/elapsed).toFixed(1),y=(26-23*p[k]/(peak||1)).toFixed(1);
  if(p.time-prev>2500){path+='M';dots+='<circle cx="'+x+'" cy="'+y+'" r="1.5" fill="currentColor"/>'}
  else path+='L';
  path+=x+','+y;prev=p.time;
 }
 return '<div class="mini"><svg viewBox="0 0 160 29" preserveAspectRatio="none" aria-hidden="true"><path d="M0 26h160" stroke="#303943" stroke-dasharray="3 4"/><path d="'+path+'" stroke="currentColor" fill="none" stroke-width="1.6" vector-effect="non-scaling-stroke"/>'+dots+'</svg>近 10 分钟峰值　'+amount(peak,k)+'</div>';
}
function summary(ps,id){
 const stats=aggregate(ps);
 return `<div class="detailgrid">${visibleKeys().map(k=>`<div style="--tone:${colors[keys.indexOf(k)]}"><label>${labels[k]}${k==='gpu'?' · 最忙引擎':''}</label>${metric(stats[k],k,false)}${miniTrend(activity[id],k)}</div>`).join('')}</div>`;
}
function processCards(ps){
 return ps.slice().sort((a,b)=>(b.vram??0)-(a.vram??0)||b.ram-a.ram).map(p=>`<div class="proc"><div class="sidehead"><strong class="ellipsis">${esc(p.name.endsWith('.exe')?p.name:p.name+'.exe')}</strong><span>PID ${p.pid}</span></div>
 <div class="meta">${visibleKeys().map(k=>`<span>${labels[k]} ${amount(p[k],k)}</span>`).join('')}</div>
 <div class="meta"><span>父进程 ${p.parent}</span><span>I/O ${amount(p.io,'io')}</span></div></div>`).join('');
}
const info=`<h2>监控说明</h2><h3>本机采样</h3><p>每秒读取一次系统负载和本地对话状态，数据源未变化时复用上次查询结果。趋势保留最近 10 分钟，曲线纵轴随样本范围调整。鼠标悬停可对照同一时刻的各项读数。</p>
<h3>工作状态</h3><p>展示未归档主对话。状态来自最近一轮，活动文字取最近记录的事件。子代理合并到主对话。超过 15 分钟未更新的执行中回合标为「无更新」。已结束的对话仍可能留有后台进程。</p>
<h3>进程归属</h3><p>采集器只在当前桌面的受支持工具进程中匹配已知对话标记，子进程沿用这一归属。没有匹配到标签的进程计入「共享与未归属」。短于采样间隔的任务可能不会出现。</p>
<p>破折号表示没有可归属的进程或缺少计数器读数。云端推理的 CPU、GPU 和内存不在本机采集范围内。Tokens 为对话索引中的累计值。</p>
<h3>指标口径</h3><p>CPU 按逻辑处理器总容量归一化。内存取进程工作集，跨进程可能包含共享页。I/O 为进程读写字节速率。资源分布按整机总容量估算，圆心只统计已归属的对话。</p>
<p>点击显卡卡片切换表格和分布图。「显存」切换全部显卡的趋势指标。独显优先显示专用显存，核显优先显示共享显存。共享额度来自系统内存，不能加到物理内存容量上。详情分列每张卡的专用与共享用量。整卡利用率优先读取 NVIDIA 驱动，进程 GPU 取 Windows 最忙引擎与可用的 NVIDIA 计算负载读数中较大的一项。多进程取峰值。某些 CUDA 任务缺少进程级数据，整卡与进程读数可能不同。</p>
<h3>本机接口</h3><p>快照包含最新的整机、各卡与对话用量。会话代号每次启动后更新，快照省略标题、路径、原始 ID 和进程名。</p>
${kv('JSON',copy('curl.exe -H "X-Pulse: 1" '+window.location?.origin+'/api/v1/snapshot','快照命令'))}
${kv('Prometheus',copy(window.location?.origin+'/metrics','采集地址'))}
<button type="button" id="exportSnapshot">下载最新快照 · JSON</button>
<h3>隐私与运行</h3><p>仅监听 127.0.0.1。本机程序可读取看板中的对话信息。暂停只冻结页面，恢复时同步最新采样。连续约 3 分钟没有数据请求时，看板服务自动退出。</p>`;
function renderDrawer(){
 const f=state.focus;if(!f)return;
 let html='',title='对话详情';
 if(f.kind==='info'){title=source?.brand||'Pulse';html=info}
 else if(f.kind==='process'){
  title='进程详情';
  const p=processes.find(p=>p.key===f.id);
  if(!p)html='<p>该进程已退出或当前无法读取。</p>';
  else html=`<h2>${esc(p.name)}</h2>${summary([p])}${adapterRows([p])}${kv('进程号',p.pid)}${kv('父进程号',p.parent)}${kv('启动时间',when(p.born))}${kv('读写速率',amount(p.io,'io'))}${kv('所属对话',p.session?esc(p.session.title):'共享与未归属')}${p.tag?kv('来源线程',copy(p.tag,'线程 ID')):''}`;
 }else if(f.id==='shared'){
  title='进程详情';const ps=processes.filter(p=>!p.owner);
  html=`<h2>共享与未归属</h2><p>包括共享服务和缺少可验证对话标签的工具进程。下列用量未计入任何对话。</p>${summary(ps)}${adapterRows(ps)}<h3>本机进程 · ${ps.length}</h3>${processCards(ps)}`;
 }else{
  const s=lookup.get(f.id);
  if(!s)html='<p>该对话已归档或暂时无法读取。</p>';
  else {
   const ps=s.ps;
   html=`${badge(s)}<h2>${esc(s.title)}</h2><p>${esc(s.project)} · ${esc(s.model||'模型未知')}</p>
   ${summary(ps,s.id)}
   ${ps.length?`<p>已根据对话标记和进程树关联 ${ps.length} 个进程。${s.live?'':'本轮已结束或暂无更新，后台进程仍在运行。'}</p>`:'<p>当前未找到独立的本机进程。共享服务与云端推理不计入对话用量。</p>'}
   ${adapterRows(ps)}${s.activity?kv('最近活动',esc(s.activity)):''}
   ${kv('最近更新',when(s.updatedMs))}${kv('本轮开始',when(s.startedMs))}${kv('本轮时长',duration(s.startedMs&&(s.endedMs||active(s))?(s.endedMs||current.now.time)-s.startedMs:null))}
   ${kv('累计 Tokens',s.tokens?.toLocaleString('zh-CN')??'—')}${kv('读写速率',amount(sum(ps,'io'),'io'))}
   ${kv('工作目录',copy(s.cwd,'工作目录'))}${kv('对话 ID',copy(s.id,'对话 ID'))}
   ${s.children.length?'<h3>活动子代理 · '+s.children.length+'</h3>'+s.children.map(c=>`<div class="proc"><div class="sidehead"><strong class="ellipsis">${esc(c.title)}</strong>${badge(c)}</div><div class="meta">${esc(c.activity)} · ${esc(c.model||'')} · ${compact(c.tokens)} Tokens</div></div>`).join(''):''}
   ${ps.length?`<h3>本机进程 · ${ps.length}</h3>${processCards(ps)}`:''}`;
  }
 }
 $('drawerTitle').textContent=title;
 markup($('body'),html);
}
function openPanel(kind,id){
 state.focus={kind,id};if(kind==='thread')buildActivity(id);
 renderDrawer();$('drawer').showModal();$('drawer').scrollTop=0;
}
function showSignal(){
 $('signal').className='signal'+(!connected?' error':state.paused?' paused':'');
 $('signal').lastElementChild.textContent=!connected?'连接中断':state.paused?'已暂停':'实时监测';
 const button=$('pause');
 if(button.dataset.mode!==String(state.paused)){button.innerHTML=icon(state.paused?'play':'pause');button.dataset.mode=String(state.paused)}
 button.title=state.paused?'恢复刷新':'暂停刷新';
 button.setAttribute('aria-label',button.title);
}
function render(){
 const focused=document.activeElement;
 const action=focused?.closest('button, tr');
 const selector=action&&['device','open','filter','sort','copy'].find(k=>action.dataset[k]!=null);
 $('clock').textContent=clock(current.now.time);
 $('warning').hidden=!current.warning;$('warning').textContent=current.warning||'';
 derive();renderCards();renderList();renderRing();
 if(state.focus&&state.focus.kind!=='info')renderDrawer();
 if(selector&&!action.isConnected)document.querySelector('[data-'+selector+'="'+CSS.escape(action.dataset[selector])+'"]')?.focus({preventScroll:true});
}
let fetching=false,lastRequest=0;
async function sample(){
 if(fetching)return;
 // Keep the local service alive without replaying the same frozen history
 // every second. The next visible/resumed request fills in all missing points.
 const idle=current&&(state.paused||document.hidden);
 if(idle&&Date.now()-lastRequest<30000)return;
 lastRequest=Date.now();fetching=true;
 try{
  const r=await fetch('/api/live?epoch='+epoch+'&after='+(idle?Number.MAX_SAFE_INTEGER:seenPoints()),{headers:{'X-Pulse':'1'},cache:'no-store',signal:AbortSignal.timeout(4800)});
  if(!r.ok)throw Error(r.status);
  if(idle){await r.body?.cancel();return}
  const payload=await r.json();const reconnect=!connected;connected=true;
  if(!state.paused||!current){
   if(reconnect||payload.epoch!==epoch||payload.sample.now.time!==source?.now.time){receive(payload);render()}
  }
 }catch(error){
  connected=false;$('warning').hidden=false;$('warning').textContent='实时采样暂不可用，正在重连。若采集器已退出，请重新打开应用。';
  console.warn('Pulse',error.name);
 }finally{fetching=false;showSignal()}
}
function select(parent,key,val){
 document.querySelectorAll(parent+' [data-'+key+']').forEach(b=>{
  b.classList.toggle('on',b.dataset[key]===String(val));b.setAttribute('aria-pressed',b.classList.contains('on'));
 });
}
function resetScroll(){$('scroll').scrollTo(0,0)}
let toastTimer;
function toast(msg){
 const item=$('drawer').open?$('body'):$('toast');
 let el=$('toast');
 if(item!==el)$('drawer').append(el);else document.body.append(el);
 el.hidden=false;el.textContent=msg;clearTimeout(toastTimer);
 toastTimer=setTimeout(()=>el.hidden=true,1500);
}
document.addEventListener('click',async e=>{
 const b=e.target.closest('button,tr[data-open]');
 if(!b)return;
 const d=b.dataset;
 if(b.id==='exportSnapshot'){
  b.disabled=true;
  try{
   const r=await fetch('/api/v1/snapshot',{headers:{'X-Pulse':'1'},cache:'no-store',signal:AbortSignal.timeout(4800)});
   if(!r.ok)throw Error();
   const frame=await r.json();
   const link=document.createElement('a');
   link.href=URL.createObjectURL(new Blob([JSON.stringify(frame,null,2)],{type:'application/json'}));
   link.download='pulse-'+frame.sampled_at_ms+'.json';
   link.click();setTimeout(()=>URL.revokeObjectURL(link.href),10000);
  }catch{toast('下载失败，请检查采集器连接')}
  finally{b.disabled=false}
  return;
 }
 if(b.id==='info')return openPanel('info');
 if(b.id==='close')return $('drawer').close();
 if(b.id==='pause'){
  state.paused=!state.paused;showSignal();if(!state.paused)sample();return;
 }
 if(d.copy!=null){
  try{await navigator.clipboard.writeText(d.copy);toast('已复制')}catch{toast('复制失败，请手动选取文本')}return;
 }
 if(!current)return;
 if(d.view){
  state.view=d.view;state.filter='all';state.sort='';state.query='';$('search').value='';
  $('search').placeholder=d.view==='threads'?'搜索对话或项目':'搜索进程、PID 或对话';
  $('search').setAttribute('aria-label',$('search').placeholder);
  select('nav','view',state.view);resetScroll();renderList();
 }
 if(d.device&&source.cards.some(g=>g.id===d.device)){state.device=d.device;hover=null;project();render();return}
 if(d.plot){state.plot=d.plot;select('#charts','plot',state.plot);renderCards();return}
 if(d.range){state.range=Number(d.range);select('#range','range',state.range);renderCards()}
 if(d.metric){state.metric=d.metric;select('#resource','metric',state.metric);renderRing()}
 if(d.filter){state.filter=d.filter;resetScroll();renderList()}
 if(d.sort){
  if(state.sort!==d.sort){state.sort=d.sort;state.desc=d.sort!=='name'}
  else if(state.desc===(d.sort!=='name'))state.desc=!state.desc;
  else state.sort='';
  resetScroll();renderList();
 }
 if(d.open)openPanel(state.view==='threads'?'thread':'process',d.open);
 if(d.thread||b.id==='shared')openPanel('thread',d.thread||'shared');
});
$('drawer').addEventListener('click',e=>{if(e.target===$('drawer')&&e.clientX<$('drawer').getBoundingClientRect().left)$('drawer').close()});
$('drawer').addEventListener('close',()=>{state.focus=null;activity={};markup($('body'),'')});
$('search').addEventListener('input',e=>{state.query=e.target.value;resetScroll();if(current)renderList()});
document.addEventListener('keydown',e=>{
 if($('drawer').open||e.ctrlKey||e.altKey||e.metaKey)return;
 if(e.key==='/'&&e.target!==$('search')){e.preventDefault();$('search').focus()}
 if((e.key==='Enter'||e.key===' ')&&e.target.matches('tr[data-open]')){e.preventDefault();e.target.click()}
});
let raf,cursorRaf;
function positionCursor(value){
 if(hover===value)return;
 hover=value;
 if(!cursorRaf)cursorRaf=requestAnimationFrame(()=>{cursorRaf=0;cardDefs.forEach(updateCursor)});
}
$('cards').addEventListener('pointermove',e=>{
 const chart=e.target.closest('.chart');
 if(!chart){positionCursor(null);return}
 const box=chart.getBoundingClientRect();
 positionCursor(Math.max(0,Math.min(1,(e.clientX-box.left-5)/Math.max(1,box.width-13))));
});
$('cards').addEventListener('pointerleave',()=>positionCursor(null));
window.addEventListener('resize',()=>{cancelAnimationFrame(raf);raf=requestAnimationFrame(renderCards)});
document.addEventListener('visibilitychange',()=>{if(!document.hidden)sample()});
sample();setInterval(sample,1000);
