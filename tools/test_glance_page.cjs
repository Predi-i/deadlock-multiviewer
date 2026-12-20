// Test-only: execute the shipped phone page script, with a controlled fetch and visibility
// clock. No browser extension, network, GPU, actual phone, game input or simulated human.
const vm = require('node:vm');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const html = fs.readFileSync(0,'utf8');
const code = html.match(/<script>([\s\S]*?)<\/script>/)[1];
const nodes = Object.fromEntries(['#state','b'].map(k => [k,{textContent:'',style:{}}]));
const events = {}, timers = new Map();
let next = 0, elapsed = 0, answer, resume = null, waitNext = false;
const document = {hidden:false,querySelector:k=>nodes[k],addEventListener:(k,fn)=>{events[k]=fn}};
const sandbox = {document,window:{addEventListener:(k,fn)=>{events[k]=fn}},location:{hash:'#local'},
 performance:{now:()=>elapsed},AbortController,
 setTimeout:(fn,delay)=>{timers.set(++next,{fn,delay}); return next},
 clearTimeout:key=>{timers.delete(key)},
 fetch:async()=>{if(waitNext){waitNext=false;await new Promise(r=>{resume=r})}return {ok:true,json:async()=>answer}}};
const context = vm.createContext(sandbox);
const tick = () => new Promise(resolve=>setImmediate(resolve));
async function exercise(){
 answer=['#c5dad8','Камера игры   #1 Bebop',500];
 vm.runInContext(code,context);await tick();
 assert.equal(nodes['#state'].textContent,'Игра #1 Bebop');
 assert.equal(nodes.b.textContent,'Слежу, подсказок нет');
 answer=['#ffc14a','Игра #1   Переключи на #12 Ivy · ≤0,5с',125];
 await vm.runInContext('update()',context);
 assert.equal(nodes['#state'].textContent,'Игра #1');
 assert.match(nodes.b.textContent,/#12 Ivy · ≤0,5с/);
 const expiry=[...timers.values()].find(x=>x.delay===125);assert.ok(expiry);expiry.fn();
 assert.doesNotMatch(nodes.b.textContent,/#12/);
 waitNext=true;
 const pending=vm.runInContext('update()',context);
 assert.ok(resume);document.hidden=true;events.visibilitychange();
 document.hidden=false;events.visibilitychange();resume();await pending;
 assert.doesNotMatch(nodes.b.textContent,/#/,'a response sent before returning to the tab is never restored');
 // A new-generation response that happens to have the SAME slot is valid again.
 await vm.runInContext('update()',context);
 assert.match(nodes.b.textContent,/#12/);
 answer=['#acb3bf','Пауза или сбой часов',550];await vm.runInContext('update()',context);
 assert.doesNotMatch(nodes['#state'].textContent+nodes.b.textContent,/#/);
 answer=['#ffc14a','Игра #1   Переключи на #12 Ivy',125];waitNext=true;
 const old=vm.runInContext('update()',context);elapsed+=130;resume();await old;
 assert.doesNotMatch(nodes.b.textContent,/#12/,'round-trip time alone can exhaust a short lease');
}
exercise().catch(error=>{console.error(error);process.exitCode=1;});
