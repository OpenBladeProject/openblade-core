// Writes thermal-history-v2.json beside itself: node tools/openblade-windows-host/tests/data/generate-thermal-history-v2.js
// It derives the vectors from docs/windows-rust-thermal-history.md, not from either reader.
'use strict';
const fs=require('fs'),crypto=require('crypto');
const J=f=>JSON.parse(fs.readFileSync(__dirname+'/'+f,'utf8'));
const sha=b=>crypto.createHash('sha256').update(b).digest('hex');
const Z='0'.repeat(64),C='service-thermal-mutation-v1/rows-v1';
const L=(...f)=>f.join('\n')+'\n';
const fanOf=n=>J('fan-history-v4.json').cases.find(c=>c.name===n).fan;
const ENTRY=fanOf('balanced entry at maximum'),STEP=fanOf('service step without a request');
ENTRY.requested={settings:null,value:null};
const BATTERY=J('battery-history-v1.json').battery,TFC=J('temporary-charge-history-v1.json').tfc;
// --- rows
const rows={};
let id=0;
const A='7'.repeat(64),B='8'.repeat(64);
const guid=n=>`aaaaaaaa-bbbb-cccc-dddd-${String(n).padStart(12,'0')}`;
function req(key,kind,o={}){
  // returns request object
  const n=++id;
  const run=o.run||A;
  const sid='S-1-5-21-111-222-333-1002';
  const r={key,n,run,kind,sid,pid:42,session:7};
  if(kind==='entry'||kind==='step'){
    r.fan=structuredClone(kind==='entry'?ENTRY:STEP);
    if(kind==='step')r.fan.targets=[3000+100*(n%20),2600];
    if(o.fixed){
      r.fan={contract:'service-battery-policy-v1/rz09-0581-fan-linked-v3',requested:{settings:null,value:{lifetime:1,value:1}},intent:{mode:1,rpm:3700},selector:0,entry:false,source:0,preflight:STEP.preflight,ids:STEP.ids,cleanup:STEP.cleanup};
    }
    r.intent=sha(JSON.stringify(r.fan));
  }
  if(kind==='battery'||kind==='charge'){
    const fo=o.over?bind(o.over):null;
    const rec=structuredClone(kind==='battery'?BATTERY:TFC);
    rec.fan_owner=fo;
    r[kind==='battery'?'battery':'tfc']=rec;
    r.intent=sha(JSON.stringify(rec));
  }
  if(kind==='performance')r.destination=1,r.intent=sha('null');
  if(kind==='hyperBoost')r.destination=100,r.intent=sha('null');
  return r;
}
const bind=r=>sha(L('OpenBlade.BatteryFanOwner.v1',guid(r.n),r.run,r.sid,r.pid,r.session,r.intent));
function row(r,p,extra){
  const name=`${r.key}:${p}`;
  const v={};
  if(r.tfc)v.tfc=r.tfc;
  if(r.battery)v.battery=r.battery;
  Object.assign(v,{request:guid(r.n),owner:r.run,user_sid:r.sid,caller_pid:r.pid,session:r.session,requested:null,destination:r.destination||0,intent:r.intent,progress:p});
  if(r.fan)v.fan=r.fan;
  if(extra)v.reconciled=extra;
  rows[name]=JSON.stringify(v);
  return name;
}
const run=(r,...ps)=>ps.map(p=>Array.isArray(p)?row(r,p[0],p[1]):row(r,p));
const P={entry:[0,10,11,12,13,14,15,16,17,30],step:[0,10,11,12,13,30],back:[31,40,41,42,43,50],battery:[0,60,61,62],charge:[0,70,71,72],performance:[0,1,2,3,4,5],hyperBoost:[0,1,2,3,4,5],unsent:[0,6]};
const text=ns=>ns.map(n=>rows[n]+'\n').join('');
// --- files
const active=(q,h,d,t)=>d.n?L('OpenBlade.ThermalActive.v2',q,h,d.n,d.d,C)+'\n'+t:q?L('OpenBlade.ThermalActive.v1',q,h,C)+'\n'+t:t;
const none={n:0,d:Z};
const N=(k,q)=>`thermal-history/${k}-${String(q).padStart(20,'0')}.bin`,ACTIVE='thermal-mutation.journal',STAGE='thermal-mutation.journal.rollover';
function sealed(q,prev,d,seg){
  const t=text(seg);
  return d.n?L('OpenBlade.ThermalCheckpoint.v2',q,prev,sha(t),t.length,seg.length,d.n,d.d,C):L('OpenBlade.ThermalCheckpoint.v1',q,prev,sha(t),t.length,seg.length,C);
}
// state: {files (segments), q, head, d, tail:[names]}
const start=(tail,d=none)=>({files:{},q:0,head:Z,d,tail});
const journal=s=>active(s.q,s.head,s.d,text(s.tail));
// A stored file: literal text, then the rows by name.
const stored=(literal,ns)=>[literal,...ns];
const head=s=>active(s.q,s.head,s.d,'');
function roll(s,at){
  const seg=s.tail.slice(0,at),keep=s.tail.slice(at),q=s.q+1;
  const cp=sealed(q,s.head,s.d,seg),h=sha(cp);
  const n={files:{...s.files},q,head:h,d:none,tail:keep};
  const next=active(q,h,none,text(keep));
  const rec=keep.length?L('OpenBlade.ThermalRoll.v2',sha(journal(s)),sha(next),h,text(keep).length,sha(text(keep)),C):L('OpenBlade.ThermalRoll.v1',sha(journal(s)),sha(next),h,C);
  n.files[N('segment',q)]=stored('',seg);
  n.files[N('checkpoint',q)]=stored(cp,[]);
  n.files[N('roll',q)]=stored(rec,[]);
  return n;
}
function compact(s,drop){
  let d={...s.d};
  for(const k of drop){
    const ns=s.tail.filter(n=>n.startsWith(k+':'));
    if(!ns.length)throw k;
    d={n:d.n+1,d:sha(L('OpenBlade.ThermalDroppedRequest.v1',d.d,sha(text(ns))))};
  }
  return{...s,d,tail:s.tail.filter(n=>!drop.includes(n.split(':')[0]))};
}
const all=(s,extra)=>({[ACTIVE]:stored(head(s),s.tail),...s.files,...extra});
const more=(s,...ns)=>({...s,tail:[...s.tail,...ns.flat()]});
// --- requests
const p1=run(req('performance','performance'),...P.performance),p2=run(req('performance-2','performance'),...P.unsent);
const e=req('entry','entry'),E=run(e,...P.entry);
const s=[1,2,3,4,5,6].map(n=>req('step-'+n,'step'));
const St=s.map(r=>run(r,...P.step));
const hb=run(req('hyperboost','hyperBoost'),...P.hyperBoost);
const charge=run(req('charge','charge'),...P.charge);
const unsent=run(req('step-unsent','step'),...P.unsent);
const after=run(req('performance-3','performance'),...P.performance);
const bat1=run(req('battery-over-step-1','battery',{over:s[0]}),...P.battery);
const bat2=run(req('battery-over-step-2','battery',{over:s[1]}),...P.unsent);
const batE=run(req('battery-over-entry','battery',{over:e}),...P.battery);
const batS6=run(req('battery-over-step-6','battery',{over:s[5]}),...P.battery);
const chargeOver=run(req('charge-over-step-2','charge',{over:s[1]}),...P.charge);
const back=k=>run(s[k-1],...P.back);
const looked=run(s[0],0,10,11,12,13,[90,{of:13,observed:[[STEP.selector,1],[STEP.selector,1]]}]);
const e2r=req('entry-2','entry'),E2=run(e2r,...P.entry);
const eBr=req('other-run-entry','entry',{run:B}),EB=run(eBr,...P.entry);
const sb=[1,2].map(n=>req('other-run-step-'+n,'step',{run:B}));
const SB=sb.map(r=>run(r,...P.step)),SBback=run(sb[1],...P.back);
const fixedr=req('fixed','step',{fixed:true}),FX=run(fixedr,...P.step);
// An entry of HyperBoost that a look closed: found in it, which owns it, and found out of it.
const look=(r,mode)=>run(r,0,1,2,3,4,[90,{of:4,observed:[[mode,0],[mode,0]]}]);
const hbLooked=look(req('hyperboost-looked','hyperBoost'),7),hbUnsent=look(req('hyperboost-unsent','hyperBoost'),2);
// The rows that end an ownership once a reading finds firmware out of it.
const hbEnded=run(req('hyperboost-ended','hyperBoost'),...P.unsent);
const flat=(...a)=>a.flat(9);
// --- operations: what each reader derives from the journal alone
const ops=[];
const op=(name,from,to,o={})=>ops.push({name,kind:to.q===from.q?'compaction':'roll',before:all(from),after:all(to),dropped:to.q===from.q?to.d.n:0,...o});
const split=(name,seg,keep,o,base=start([]))=>{
  const f={...base,tail:flat(seg,keep)};
  op(name,f,roll(f,flat(seg).length),o);
  return roll(f,flat(seg).length);
};
split('nothing live seals everything',[p1,p2],[]);
const heldFans=split('held fans',[p1],[E,St[0]]);
split('a live charge',[p1],[charge]);
split('owned HyperBoost',[p1],[hb],{hyperBoost:true});
split('all three',[p1],[hb,charge,E,St[0]],{hyperBoost:true});
split('unsent rows after the live ones',[p1],[E,St[0],unsent]);
split('an earlier hold that ended',[p1,E,St[0],St[1],back(2),p2],[E2,St[2]]);
split('the last of several boundaries',[p1,p2,after],[E]);
split('owned HyperBoost that a look closed',[p1],[hbLooked],{hyperBoost:true});
split('owned HyperBoost that a look closed, with held fans',[p1],[hbLooked,E,St[0]],{hyperBoost:true});
split('a HyperBoost that a look closed and that ended',[p1,hbLooked,hbEnded],[E,St[0]],{hyperBoost:true});
split('an entry that a look found unsent',[p1,hbUnsent],[E,St[0]],{hyperBoost:true});
const dirty=compact(start(flat(p1,E,St[0],St[1],St[2],St[3])),['step-1','step-2']);
op('a compacted journal',dirty,roll(dirty,p1.length));
const dirtyDone=more(dirty,back(4));
op('a compacted journal with nothing live',dirtyDone,roll(dirtyDone,dirtyDone.tail.length));
const second=more(heldFans,back(1),p2,E2,St[2]);
op('after a split roll',second,roll(second,flat(E,St[0],back(1),p2).length));
const secondFull=more(heldFans,back(1));
op('a full roll after a split one',secondFull,roll(secondFull,secondFull.tail.length));
const squeeze=(name,tail,drop,o,base)=>{
  const f=base||start(flat(tail));
  op(name,f,compact(f,drop),o);
  return compact(f,drop);
};
squeeze('replaced steps',[E,St[0],St[1],St[2]],['step-1','step-2']);
squeeze('a step that was not sent',[E,St[0],unsent,St[1]],['step-1','step-unsent']);
squeeze('an entry that was not sent',[E,run(req('entry-unsent','entry'),...P.unsent),St[0],St[1]],['step-1']);
squeeze('only older than the owner',[E,St[0],St[1],unsent],['step-1']);
squeeze('a step named by a charge limit',[E,St[0],bat1,St[1],bat2,St[2],St[3]],['step-3']);
squeeze('an entry named by a charge limit',[E,batE,St[0],St[1]],['step-1']);
squeeze('a step named by a charge',[E,St[0],St[1],chargeOver,St[2]],['step-1']);
squeeze('a step settled by a reading',[E,looked,St[1],St[2]],['step-2']);
squeeze('several entries',[E,St[0],St[1],back(2),E2,St[2],St[3]],['step-1','step-3']);
squeeze('another run',[EB,SB,SBback,E,St[0],St[1]],['step-1']);
squeeze('other rows around it',[p1,charge,E,St[0],St[1],St[2]],['step-1','step-2']);
squeeze('fixed fans in between',[E,St[0],FX,St[1]],['step-1']);
squeeze('a compacted journal again',null,['step-3'],{},dirty);
squeeze('after a segment',null,['step-1','step-3'],{},more(heldFans,St[2],St[3]));
squeeze('HyperBoost kept',[hb,E,St[0],St[1]],['step-1'],{hyperBoost:true});
squeeze('HyperBoost kept that a look closed',[hbLooked,E,St[0],St[1]],['step-1'],{hyperBoost:true});
// --- full rolls over something live, as an exit of HyperBoost without room makes one
const full=[];
const whole=(name,tail,o={})=>{
  const f=start(flat(tail));
  full.push({name,before:all(f),after:all(resealedWhole(f)),...o});
};
function resealedWhole(s_){
  return roll(s_,s_.tail.length);
}
whole('owned HyperBoost',[p1,hb,after],{hyperBoost:true});
whole('owned HyperBoost from the first row',[hb],{hyperBoost:true});
whole('a live charge',[p1,charge]);
// --- journals no operation starts from
const idle=[];
const none_=(name,kind,tail,o={})=>idle.push({name,kind,before:all(start(flat(tail))),...o});
none_('held fans from the first row','roll',[E,St[0]]);
none_('an unsettled row','roll',[p1,run(req('open','performance'),0,1)]);
none_('an unsettled step','roll',[p1,E,run(s[4],0,10)]);
none_('no rows are replaced','compaction',[E,St[0]]);
none_('only a named step is replaced','compaction',[E,St[0],bat1,St[1]]);
none_('no fans are held','compaction',[E,St[0],St[1],back(2)]);
none_('an unsettled row after replaced steps','compaction',[E,St[0],St[1],run(s[4],0)]);
none_('only settled performance rows','compaction',[p1]);
// --- whole histories
const hist=[];
const read=(name,s_,o={})=>hist.push({name,files:o.files||all(s_),accepted:true,dropped:s_.d.n,rows:s_.tail.length,...o,});
read('rows after a split roll',more(heldFans,St[1]));
read('released after a split roll',more(heldFans,back(1)));
const sq=compact(more(heldFans,St[2],St[3]),['step-1','step-3']);
read('a split roll whose carried rows were compacted',sq);
const sq2=roll(more(sq,back(4)),more(sq,back(4)).tail.length);
read('and then sealed',sq2);
read('and more rows after that',more(sq2,p2));
const sq3f=more(sq,back(4),E2);
const sq3=roll(sq3f,sq3f.tail.length-E2.length);
read('two split rolls and a compaction',sq3);
read('two split rolls',roll(second,flat(E,St[0],back(1),p2).length));
read('compacted before the first segment',dirty);
// Refusals: each breaks one rule, and every digest elsewhere agrees with it.
const bad=(name,files)=>hist.push({name,files,accepted:false});
const V2=(q,h,n,d,c=C,t=dirty.tail)=>({[ACTIVE]:stored(L('OpenBlade.ThermalActive.v2',q,h,n,d,c)+'\n',t)});
const dd=dirty.d;
bad('no dropped request',V2(0,Z,0,Z));
bad('no dropped request with a digest',V2(0,Z,0,dd.d));
bad('a count with a leading zero',V2(0,Z,'02',dd.d));
bad('a signed count',V2(0,Z,'+2',dd.d));
bad('a count that is no number',V2(0,Z,'two',dd.d));
bad('a count past 64 bits',V2(0,Z,'18446744073709551616',dd.d));
bad('an uppercase digest',V2(0,Z,2,dd.d.toUpperCase()));
bad('a short digest',V2(0,Z,2,dd.d.slice(1)));
bad('the count and digest swapped',V2(0,Z,dd.d,2));
bad('another contract',V2(0,Z,2,dd.d,C+'x'));
bad('a head before the first segment',V2(0,'1'.repeat(64),2,dd.d));
bad('no head after a segment',V2(1,Z,2,dd.d));
bad('compacted to no rows',V2(0,Z,2,dd.d,C,[]));
bad('a header without the digest',{[ACTIVE]:stored(L('OpenBlade.ThermalActive.v2',0,Z,2,C)+'\n',dirty.tail)});
bad('a header with one field more',{[ACTIVE]:stored(L('OpenBlade.ThermalActive.v2',0,Z,2,dd.d,C,'x')+'\n',dirty.tail)});
bad('a v1 header before the first segment',{[ACTIVE]:stored(L('OpenBlade.ThermalActive.v1',0,Z,C)+'\n',dirty.tail)});
bad('a v1 header with v2 fields',{[ACTIVE]:stored(L('OpenBlade.ThermalActive.v1',0,Z,2,dd.d,C)+'\n',dirty.tail)});
bad('a later header version',{[ACTIVE]:stored(L('OpenBlade.ThermalActive.v3',0,Z,2,dd.d,C)+'\n',dirty.tail)});
bad('a header without its blank line',{[ACTIVE]:stored(L('OpenBlade.ThermalActive.v2',0,Z,2,dd.d,C),dirty.tail)});
// checkpoint v2, resealed around each change
function resealed(s_,at,cpText,recText){
  const n=roll(s_,at);
  const q=n.q;
  const cp=cpText?cpText(n):n.files[N('checkpoint',q)][0];
  const h=sha(cp);
  const keep=s_.tail.slice(at);
  n.files[N('checkpoint',q)]=[cp];
  const next=active(q,h,none,text(keep));
  const f={old:sha(journal(s_)),next:sha(next),h,len:text(keep).length,k:sha(text(keep)),v:keep.length?2:1,c:C};
  const g=recText?{...f,...recText(f)}:f;
  n.files[N('roll',q)]=[g.raw||(g.v===2?L('OpenBlade.ThermalRoll.v2',g.old,g.next,g.h,g.len,g.k,g.c):L('OpenBlade.ThermalRoll.v1',g.old,g.next,g.h,g.c))];
  n.head=h;
  return n;
}
const dt=dirtyDone.tail,dtx=text(dt);
const cpv=(n,d,v='v2')=>()=>L('OpenBlade.ThermalCheckpoint.'+v,1,Z,sha(dtx),dtx.length,dt.length,n,d,C);
hist.push({name:'a compacted journal sealed whole',files:all(resealed(dirtyDone,dt.length)),accepted:true,dropped:0,rows:0});
bad('a checkpoint without a dropped request',all(resealed(dirtyDone,dt.length,cpv(0,Z))));
bad('a checkpoint with a leading zero',all(resealed(dirtyDone,dt.length,cpv('02',dd.d))));
bad('a checkpoint with an uppercase digest',all(resealed(dirtyDone,dt.length,cpv(2,dd.d.toUpperCase()))));
bad('a checkpoint with the count and digest swapped',all(resealed(dirtyDone,dt.length,cpv(dd.d,2))));
bad('a checkpoint of another count than its journal',all(resealed(dirtyDone,dt.length,cpv(3,dd.d))));
bad('a checkpoint of another digest than its journal',all(resealed(dirtyDone,dt.length,cpv(2,'1'.repeat(64)))));
bad('a v1 checkpoint with v2 fields',all(resealed(dirtyDone,dt.length,cpv(2,dd.d,'v1'))));
bad('a later checkpoint version',all(resealed(dirtyDone,dt.length,cpv(2,dd.d,'v3'))));
bad('a checkpoint that hides what was dropped',all(resealed(dirtyDone,dt.length,()=>L('OpenBlade.ThermalCheckpoint.v1',1,Z,sha(dtx),dtx.length,dt.length,C))));
// roll v2
const src=start(flat(p1,E,St[0])),at=p1.length;
const rl=(name,g,s_=src,a=at)=>bad(name,all(resealed(s_,a,null,g)));
hist.push({name:'a split roll',files:all(resealed(src,at)),accepted:true,dropped:0,rows:src.tail.length-at});
rl('a roll that carries no bytes',f=>({len:0}));
rl('a roll of a shorter carry',f=>({len:f.len-1}));
rl('a roll of a longer carry',f=>({len:f.len+1}));
rl('a roll with a leading zero',f=>({len:'0'+f.len}));
rl('a roll of a carry past the bound',f=>({len:1048577}));
const part=text(src.tail.slice(at)).slice(0,-1);
rl('a roll whose carry ends inside a row',f=>({len:part.length,k:sha(part),old:sha(text(src.tail).slice(0,-1)),next:sha(active(1,f.h,none,part))}));
const one=text(src.tail.slice(at,-1));
rl('a roll that carries fewer rows',f=>({len:one.length,k:sha(one)}));
rl('a roll of other carried rows',f=>({k:sha('x')}));
rl('a roll of another old journal',f=>({old:sha('x')}));
rl('a roll of another new journal',f=>({next:sha('x')}));
rl('a roll of another checkpoint',f=>({h:sha('x')}));
rl('a roll of another contract',f=>({c:C+'x'}));
rl('a v1 roll beside carried rows',f=>({v:1}));
rl('a v1 roll with v2 fields',f=>({raw:L('OpenBlade.ThermalRoll.v1',f.old,f.next,f.h,f.len,f.k,C)}));
rl('a later roll version',f=>({raw:L('OpenBlade.ThermalRoll.v3',f.old,f.next,f.h,f.len,f.k,C)}));
rl('a v2 roll of a whole journal',f=>({raw:L('OpenBlade.ThermalRoll.v2',f.old,f.next,f.h,0,sha(''),C)}),start(flat(p1)),p1.length);
// Once a compaction took some of the carried rows out, only the length's own bounds judge it.
const src2=more(src,St[1]);
for(const len of [0,1048576-text(p1).length+1,1048576,4294967296,'18446744073709551615'])bad(`a carry of ${len} bytes before a compacted journal`,all(compact(resealed(src2,at,null,f=>({len})),['step-1'])));
// The rows a roll carried are gone or changed.
const lost=resealed(src,at);
bad('carried rows that are gone',all({...lost,tail:[]}));
bad('carried rows cut short',all({...lost,tail:lost.tail.slice(0,-1)}));
bad('other rows than the carried ones',all({...lost,tail:flat(E2,St[1])}));
const lostSealed=roll({...lost,tail:flat(E2,St[1],back(2))},E2.length+St[1].length+6);
bad('a segment that does not begin with the carried rows',all(lostSealed));
// A segment that leaves something live.
const cs=start(flat(p1,charge,p2,E));
bad('a split roll after a live charge',all(resealed(cs,flat(p1,charge,p2).length)));
const hs=start(flat(p1,hb,E));
bad('a split roll after owned HyperBoost',all(resealed(hs,flat(p1,hb).length)));
const hls=start(flat(p1,hbLooked,E));
bad('a split roll after owned HyperBoost that a look closed',all(resealed(hls,flat(p1,hbLooked).length)));
const fs_=start(flat(p1,E,St[0]));
bad('a split roll inside held fans',all(resealed(fs_,flat(p1,E).length)));
bad('a split roll at an unsettled row',all(resealed(src,at-1)));
fs.writeFileSync(__dirname+'/thermal-history-v2.json',JSON.stringify({
  note:'Histories with ThermalActive.v2, ThermalCheckpoint.v2 and ThermalRoll.v2 records, derived from docs/windows-rust-thermal-history.md and not from either reader. A file is its text and then the named rows, each with a line feed. operations: what makes room in the journal of before, which leaves the files of after; every cut of it is judged from before alone. full: a v1 roll of the whole journal while something is live. idle: journals beside which no such file can be. histories: what both readers accept or refuse. hyperBoost marks what only a reader with owned HyperBoost admits.',
  owners:[A,B],rows,operations:ops,full,idle,histories:hist},null,1).replace(/\n {4,}/g,m=>m.length>6?' ':m)+'\n');
  console.log(Object.keys(rows).length,'rows',ops.length,'ops',idle.length,'idle',hist.length,'hist');
