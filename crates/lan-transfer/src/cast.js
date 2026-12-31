// Inlined into both the authenticated room and its offline capture page.
function castNow(){return globalThis.performance?.now()??Date.now()}

async function captureCast(s,video,canvas){
 s.started=castNow();
 s.level??=0;
 s.bytes=0;
 const edge=Number(document.querySelector('#castQuality').value)||1440;
 const count=video.getVideoPlaybackQuality?.().totalVideoFrames;
 if(!count || count!==s.count || edge!==s.edge){
  const w=video.videoWidth,h=video.videoHeight;
  if(!w||!h)throw Error('画面不可用');
  s.count=count;s.edge=edge;
  const scale=Math.min(1,edge*(1-0.12*s.level)/Math.max(w,h));
  const width=Math.max(1,Math.round(w*scale)),height=Math.max(1,Math.round(h*scale));
  if(canvas.width!==width||canvas.height!==height){canvas.width=width;canvas.height=height}
  canvas.getContext('2d').drawImage(video,0,0,width,height);
  let body,bytes;
  if(canvas.toBlob){
   const quality=Math.max(0.45,(edge===960?0.65:edge>=1920?0.9:0.8)-0.12*s.level);
   for(const q of new Set([quality,0.45,0.2,0.09])){
    body=await new Promise(resolve=>canvas.toBlob(resolve,'image/jpeg',q));
    if(body?.type==='image/jpeg'&&body.size>0&&body.size<=(s.audio?591796:600000))break;
    body=null;
   }
   if(!body)throw Error('投屏画面过大');
   bytes=new Uint8Array(await body.arrayBuffer());
  }else{
   body=bytes=encodeCast(canvas,edge);
  }
  let same=bytes.length===s.previous?.length;
  if(same){
   if(typeof bytes==='string')same=bytes===s.previous;
   else for(let i=0;i<bytes.length;i++)if(bytes[i]!==s.previous[i]){same=false;break}
  }
  if(!same){
   s.previous=bytes;
   if(s.audio && typeof bytes!=='string'){
    bytes=s.audio.attach(bytes,600000);
    body=new Blob([bytes],{type:'image/jpeg'});
   }
   s.bytes=bytes.length;s.sent=s.started;
   return body;
  }
 }
 if(s.audio && s.previous && typeof s.previous!=='string'){
  const frame=s.audio.attach(s.previous,600000);
  if(frame!==s.previous){
   s.bytes=frame.length;s.sent=s.started;
   return new Blob([frame],{type:'image/jpeg'});
  }
 }
 // null means no HTTP request. An empty Blob renews the lease; '' ends it.
 if(s.started-s.sent<1500)return null;
 s.sent=s.started;
 return new Blob([]);
}

function castDelay(s){
 const elapsed=castNow()-s.started;
 const cost=Math.max(elapsed,Math.ceil(s.bytes/2500));
 if(s.bytes){
  if(cost>130){
   s.healthy=0;s.slow=(s.slow||0)+1;
   if(s.slow>=3){s.level=Math.min(3,s.level+1);s.slow=0}
  }else if(cost<95){
   s.slow=0;s.healthy=(s.healthy||0)+1;
   if(s.healthy>=24){s.level=Math.max(0,s.level-1);s.healthy=0}
  }
 }
 return Math.max(5,Math.max(80+30*s.level,cost)-elapsed);
}

async function uploadCast(key,jpeg){
 const headers={'X-Cast-Key':key};
 if(jpeg?.size===0)headers['X-Cast-Pulse']='1';
 const response=await fetch('/room/cast',{method:'PUT',headers,body:jpeg,redirect:'error',signal:AbortSignal.timeout(6000)});
 if(!response.ok)throw Error('投屏已结束');
}
