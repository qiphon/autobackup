import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import assert from 'node:assert/strict';
import test from 'node:test';
const script=readFileSync(new URL('../crates/lan-transfer/src/room.html',import.meta.url),'utf8').split('<script>')[1].split('</script>')[0];
for(const [query,expected,status] of [['',null,200],['?code=bad',null,200],['?code=abcdef123456&code=abcdef123456',null,200],['?code=ABCDEF123456','abcdef123456',200],['?code=abcdef123456','abcdef123456',401]]){
 test('room link '+query+' '+status,async()=>{
  const nodes={},calls=[];
  const querySelector=s=>nodes[s]??={hidden:s==='main',elements:[{},{}],reset(){},replaceChildren(){},requestSubmit(){this.pending=this.onsubmit({preventDefault(){}})}};
  runInNewContext(script,{document:{querySelector},location:{search:query,pathname:'/'},URLSearchParams,AbortSignal,
   history:{replaceState:(_,title,path)=>calls.push(path)},clearTimeout,setTimeout:()=>0,
   fetch:async(path,options)=>{
    calls.push([path,options.headers['X-Room-Code']]);
    return {ok:status===200,status,json:async()=>[],text:async()=>'expired'};
   }});
  await nodes['#login'].pending;
  assert.deepEqual(calls,expected?['/',['/room/events',expected]]:query?['/']:[]);
  assert.equal(nodes.main.hidden,!expected||status===401);
 });
}

for(const direct of [true,false]) test('screen sharing with secure context '+direct,async()=>{
 const nodes={},calls=[];
 let stopped=false,download='';
 const track={stop(){stopped=true}};
 const stream={getTracks:()=>[track],getVideoTracks:()=>[track]};
 const querySelector=s=>nodes[s]??={elements:[{},{}],reset(){},replaceChildren(){},requestSubmit(){this.pending=this.onsubmit({preventDefault(){}})}};
 const createElement=()=>({play:async()=>{},videoWidth:640,videoHeight:480,getContext:()=>({drawImage(){}}),
   toDataURL:()=> 'data:image/jpeg;base64,/9j/AAAA',click(){download=this.download}});
 runInNewContext(script,{document:{querySelector,createElement},location:{search:'?code=abcdef123456',pathname:'/'},URLSearchParams,AbortSignal,
   history:{replaceState(){}},clearTimeout,setTimeout:()=>0,isSecureContext:direct,URL:{createObjectURL:()=>'blob:test'},
   navigator:{mediaDevices:{getDisplayMedia:async()=>stream}},fetch:async(path,opts)=>{
    calls.push([path,opts]);return {ok:true,json:async()=>path==='/room/events'?[]:'ticket',blob:async()=>({})};
   }});
 await nodes['#login'].pending;
 await nodes['#cast'].onclick();
 assert.equal(calls[1][1].headers['X-Room-Code'],'abcdef123456');
 if(!direct){assert.equal(download,'AutoBackup-Cast.html');return}
 assert.equal(calls[1][1].headers.Accept,'application/json');
 assert.equal(calls[2][1].body,'/9j/AAAA');
 assert.equal(calls[2][1].headers['X-Cast-Key'],'ticket');
 nodes['#endCast'].onclick();
 assert.equal(stopped,true);
 assert.equal(calls[3][1].body,'');
});
