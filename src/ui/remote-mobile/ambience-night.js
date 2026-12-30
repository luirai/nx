// All lengths in CSS pixels. The clock is absolute, in seconds.
export const nightModes = new Set(['biolum', 'fluff', 'clouds', 'ripples']);

export function createNight(c,mode) {
 const {sin,cos,PI,exp,min,max,sqrt}=Math, tau=2*PI
 const mod=(x,n)=>x-n*Math.floor(x/n), sat=x=>min(1,max(0,x)), ease=x=>sat(x)**2*(3-2*sat(x))
 const upFacing = v => v.m < -0.08
 let seed=5871
 const rnd=()=> (seed=Math.imul(seed,1664525)+1013904223>>>0)/4294967296
 const bank=Array.from({length:420},()=>Array.from({length:10},rnd))
 let W,H,solids,rims,cloud=[],t
 // Arc length parametrization, including continuous outward normals.
 const point={},origin={}
 function perimeter(b,sheet,wide){
   const parts=[], r=b._radii[0], w=wide?b.h:b.w,h=wide?b.w:b.h
   let L=0
   function add(x,y,a,len,curve=false){parts.push({x,y,a,len,curve,start:L});L+=len}
   if(sheet&&r)add(r,r,-PI,PI*r/2,true)
   add(r,0,-PI/2,w-2*r)
   if(r)add(w-r,r,-PI/2,PI*r/2,true)
   if(!sheet){
     add(w,r,0,h-2*r);if(r)add(w-r,h-r,0,PI*r/2,true)
     add(w-r,h,PI/2,w-2*r);if(r)add(r,h-r,PI/2,PI*r/2,true)
     add(0,h-r,PI,h-2*r);if(r)add(r,r,PI,PI*r/2,true)
   }
   function at(s,d=0,out=point){
     s=sheet?min(L,max(0,s)):mod(s,L)
     let p=parts[0]
     for(let i=1;i<parts.length&&s>=parts[i].start;i++)p=parts[i]
     const u=s-p.start,a=p.a+(p.curve?u/r:0),n=cos(a),m=sin(a)
     const x=p.x+n*d+(p.curve?r*n:-u*m),y=p.y+m*d+(p.curve?r*m:u*n)
     out.x=b.x+(wide?y:x);out.y=b.y+(wide?b.h-x:y)
     out.n=wide?m:n;out.m=wide?-n:m
     return out
   }
   const edge=[]
   if(mode==='clouds')for(let s=0;s<=L;s+=12)edge.push(at(s,1.35,{}))
   return {L,at,sheet,edge}
 }
 function setWorld(g){
   W=g.w;H=g.h;solids=g.occluders
   rims=g.occluders.map(b=>perimeter(b,b===g.lower,b===g.lower&&g.wide))
   if(mode==='biolum')sparks??=seaAtlas()
   if(mode==='clouds'){
     // Each pair of adjacent samples contributes at most one segment per layer.
     const capacity=rims.reduce((n,b)=>n+2*b.edge.length,0)
     if(links.length<capacity){
       links=new Int32Array(capacity)
       segments=new Float32Array(4*capacity)
     }
   }
   // Periodic textures use normalized coordinates and survive viewport changes.
   if(!cloud.length && (mode==='clouds'||mode==='biolum'))cloud=Array.from({length:mode==='clouds'?3:1},(_,i)=>vapor(i))
 }
 // Skip only fully hidden draws. Absolute trajectories never depend on the windows.
 function hidden(x,y,pad){
   for(const b of solids){
     const dx=min(x-b.x,b.x+b.w-x)-pad,dy=min(y-b.y,b.y+b.h-y)-pad
     if(dx<0||dy<0)continue
     const r=b._radii[0]
     if(dx>=r||dy>=r||(r-dx)**2+(r-dy)**2<=r*r)return true
   }
   return false
 }
 // Periodic lattice, stretched octaves and warped ridges. No imported assets.
 function vapor(i){
   const sea=mode==='biolum',w=384,h=320,el=document.createElement('canvas')
   el.width=w;el.height=h
   const g=el.getContext('2d'),im=g.createImageData(w,h),a=im.data
   const hash=(x,y)=>bank[mod(Math.imul(x,139)+Math.imul(y,197)+i*43,419)][mod(x+3*y,10)]
   function noise(x,y,n){
     x*=n;y*=n
     let l=Math.floor(x),k=Math.floor(y),u=ease(x-l),v=ease(y-k),j=mod(l+1,n)
     l=mod(l,n)
     return (hash(l,k)*(1-u)+hash(j,k)*u)*(1-v)+(hash(l,k+1)*(1-u)+hash(j,k+1)*u)*v
   }
   for(let y=0;y<h;y++)for(let x=0;x<w;x++){
     let u=x/w,v=y/h*(sea?5:3.7),q=noise(u,v,4),z=v+.23*q+.058*noise(u,v,11)
     let f=.47*noise(u,z,5)+.27*noise(u,z,11)+.16*noise(u,z,22)+.1*noise(u,z,48)
     let p=(x+y*w)*4
     a[p]=sea?91:169;a[p+1]=sea?185:196;a[p+2]=sea?204:226
     a[p+3]=sea?4+29*ease((f-.47)*2.8):Math.round(55*ease((f-.37)*2.25)**1.7)
   }
   g.putImageData(im,0,0)
   return {el,a,w,h}
 }
 function sky(){
   for(let i=0;i<cloud.length;i++){
     const el=cloud[i].el
     const x=mod(t*(2+i*1.6)+i*237,W),y=7*sin(t*.13+i)-10
     c.globalAlpha=i===2?.49:.78
     c.drawImage(el,x-W,y,W,H+20);c.drawImage(el,x,y,W,H+20)
   }
 }
 function dot(x,y,r,a,color){
   c.fillStyle=color;c.globalAlpha=sat(a);c.beginPath();c.arc(x,y,r,0,tau);c.fill()
 }
 const halos=new Map()
 function glow(x,y,r,a,rgb,ctx=c){
   let tile=halos.get(rgb)
   if(!tile){
     tile=document.createElement('canvas');tile.width=tile.height=64
     const h=tile.getContext('2d'),g=h.createRadialGradient(32,32,0,32,32,32)
     for(let i=0;i<=12;i++)g.addColorStop(i/12,'rgba('+rgb+','+(exp(-5.2*(i/12)**2)*(1-i/12))+')')
     h.fillStyle=g;h.fillRect(0,0,64,64);halos.set(rgb,tile)
   }
   ctx.globalAlpha=sat(a);ctx.drawImage(tile,x-r,y-r,r*2,r*2)
 }
 // Each sea particle keeps its original size and halo ratio throughout its life.
 // Bake the 450 cores and halos together, with transparent gutters for filtering.
 let sparks
 function seaAtlas(){
   const el=document.createElement('canvas'), cell=54
   el.width=25*cell;el.height=18*cell
   const ctx=el.getContext('2d')
   ctx.scale(3,3);ctx.globalCompositeOperation='lighter'
   for(let i=0;i<450;i++){
     const far=i<270,row=bank[far?i:i-270+47]
     const x=(i%25)*18+9,y=Math.floor(i/25)*18+9
     if(far&&row[4]>.75)glow(x,y,5,.25,'120,211,228',ctx)
     if(!far&&row[2]>.5)glow(x,y,3+5*row[3],.44,'129,226,243',ctx)
     ctx.globalAlpha=1;ctx.fillStyle=far?'#9be4f0':'#b5eef6'
     ctx.beginPath();ctx.arc(x,y,far?.31+.39*row[3]:.3+.52*row[3],0,tau);ctx.fill()
   }
   return el
 }
 function spark(i,x,y,a){
   if(a<.002)return
   c.globalAlpha=sat(a)
   const radius=i<270?(bank[i][4]>.75?6:2):(bank[i-270+47][2]>.5?9:2)
   const u=(i%25)*54+27-radius*3,v=Math.floor(i/25)*54+27-radius*3
   c.drawImage(sparks,u,v,radius*6,radius*6,x-radius,y-radius,radius*2,radius*2)
 }
 function sea(){
   sky()
   for(let i=0;i<270;i++){
     const [u,v,z,k,j]=bank[i],x=mod(u*W+t*(1+z*3),W),y=v*H+3*sin(t*.44+k*22)
     if(hidden(x,y,6))continue
     const a=(.32+.61*j)*(.64+.36*sin(14*z+t*(.5+k)))
     spark(i,x,y,a)
   }
   for(let i=0;rims.length&&i<18;i++){
     const [u,v,z,k]=bank[i+270],b=rims[i%3===1?rims.length-1:0],phase=mod(v+t/(6+z*5),1)
     const s=(b.sheet?(.055+.89*u):u)*b.L+32*(phase-.5),crest=sin(PI*phase)**2
     const p=b.at(s,5)
     if(!upFacing(p))continue
     const wave=cloud[0],ix=Math.floor(mod((p.x-t*2)/W,1)*wave.w)
     const iy=Math.floor(sat((p.y+10-7*sin(t*.13))/(H+20))*(wave.h-1))
     const peak=crest*(.79+wave.a[(iy*wave.w+ix)*4+3]/48)
     glow(p.x,p.y,22,peak*.17,'90,185,209')
     for(let j=0;j<10;j++){
       const [m,n,f,h]=bank[10*i+j+47],q=b.at(s+(m-.5)*43,2+12*n*n*(.45+.55*phase))
       const a=peak*(.32+.64*f)*(.81+.19*sin(6*t+31*h))
       spark(270+10*i+j,q.x,q.y,a)
     }
   }
 }
 const tufts=[]
 function tuftPath(i){
   const path=new Path2D()
   let N=5+i%3
   path.moveTo(0,1);path.quadraticCurveTo(-.6,-.8,0,-2.1)
   for(let j=0;j<N;j++){
     const u=bank[i][j],ang=(j/(N-1)-.5)*2.34+.14*u,l=3.2+u*2.3
     path.moveTo(0,-2);path.quadraticCurveTo(sin(ang)*l*.36,-3.9,sin(ang)*l,-2-cos(ang)*l)
   }
   return path
 }
 function tuft(x,y,k,a,theta,i){
   if(hidden(x,y,16))return
   c.save();c.translate(x,y);c.rotate(theta);c.scale(k,k)
   glow(0,-3,8,a*.084,'228,236,252')
   c.strokeStyle='#e9f4ff';c.lineWidth=.45;c.globalAlpha=a*.85
   c.stroke(tufts[i]??=tuftPath(i));dot(0,1,.56,a,'#fff1d7');c.restore()
 }
 function fluff(){
   for(let i=0;i<60;i++){
     let [u,v,z,k,f]=bank[i]
     tuft(mod(u*(W+22)+t*(7+z*9),W+22)-11,mod(v*(H+24)-t*(1+2*f)+5*sin(t*.64+19*k),H+24)-12,.59+.42*z,.48+.46*k,.69*sin(t*.41+v*46)+.42,i)
   }
   for(let i=0;rims.length&&i<40;i++){
     let [u,v,z,k,f]=bank[100+i],b=rims[i%3===0?rims.length-1:0],p=mod(v+t/(9+5*k),1)
     let s=b.sheet?(i%2?1:-1)*(u*102+17)+(i%2?0:b.L):u*b.L
     let start=b.at(s),dir=-start.m-.35*start.n<0?-1:1
     let slide=dir*(24*ease((p-.32)/.49)-17*(1-ease(p/.31)))
     const lift=ease((p-.64)/.36),d=4.7+24*(1-ease(p/.31))+lift*(13+16*f)
     let q=b.at(s+slide,d)
     if(!upFacing(q))continue
     tuft(q.x,q.y-lift*max(0,-q.m)*17,.85+.52*z,.94*ease(p*5)*ease((1-p)*5),.48+.7*sin(t*.52+k*29)+dir*lift,i+100)
   }
 }

 // Bucket pairs of cached edge points without allocating paths for each frame.
 const bands=new Int32Array(65)
 let links=new Int32Array(0),segments=new Float32Array(0)
 function clouds(){
   sky()
   // Group thin highlights by opacity to avoid a stroke per sample.
   bands.fill(-1)
   let count=0
   for(const b of rims){
     for(let k=0;k<2;k++){
       const {a,w,h}=cloud[k]
       const offset=t*(2+k*1.6)+k*237, lift=10-7*sin(t*.13+k)
       let prev
       for(let s=0;s<=b.L;s+=12){
         const q=b.edge[s/12]
         const x=mod((q.x-offset)/W,1)*w
         const y=sat((q.y+lift)/(H+20))*(h-1)
         const l=x|0,j=y|0,u=x-l,v=y-j
         const left=(j*w+l)*4+3,right=(j*w+(l+1)%w)*4+3,next=j<h-1?w*4:0
         const density=(((1-u)*a[left]+u*a[right])*(1-v)+((1-u)*a[left+next]+u*a[right+next])*v)/55
         if(density<=.025){prev=q;continue}
         // Resolve horizontal wind along both branches of the obstacle.
         const tangent=-q.m-.18*q.n
         const drift=sin(s*.039-t*.39*tangent+k*2)+.5*sin(s*.091-t*.6*tangent)
         const d=5+4*k+2.7*drift-1.35
         const light=(.69-.26*q.m-.11*q.n)*density
         if(prev&&light>.028){
           const level=Math.round(64*light*(.4+.11*drift))
           const i=count++,j=i*4
           segments[j]=prev.x;segments[j+1]=prev.y;segments[j+2]=q.x;segments[j+3]=q.y
           links[i]=bands[level];bands[level]=i
         }
         glow(q.x+q.n*d,q.y+q.m*d,20+k*10,light*.1725,'177,206,240')
         prev=q
       }
     }
   }
   c.strokeStyle='#d8ebff';c.lineWidth=1
   for(let i=1;i<bands.length;i++){
     if(bands[i]<0)continue
     c.beginPath()
     for(let index=bands[i];index>=0;index=links[index]){
       const j=index*4
       c.moveTo(segments[j],segments[j+1]);c.lineTo(segments[j+2],segments[j+3])
     }
     c.globalAlpha=i/64;c.stroke()
   }
 }
 // Raise both the direct and reflected silver highlights by 15%.
 const silverGain=1.15,silver=[]
 function silverGradient(k){
   const x=sin(1+k),y=cos(1+k)
   const g=c.createLinearGradient(-x,-y,x,y)
   g.addColorStop(0,'#d7e4ec');g.addColorStop(.23,'#adc1d558');g.addColorStop(.61,'#94aabd24')
   g.addColorStop(.86,'#b6ccdccc');g.addColorStop(1,'#e5eef7')
   return g
 }
 function ripples(){
   c.lineCap='round'
   for(let i=0;i<(rims.length?60:36);i++){
     const [u,v,z,k,f,l]=bank[i+59],phase=mod(t/(4.8+3*z)+k,1)
     const b=i<36?null:rims[i%3===0?rims.length-1:0]
     const s=b?(b.sheet?((i-36)/3+.25+.5*u)/8:((i-36)-Math.floor((i-36)/3)-.8+.6*u)/16)*b.L:0,d=6+12*f
     const o=origin
     if(b)b.at(s,d,o)
     else {o.x=u*W;o.y=v*H}
     if(b&&!upFacing(o))continue
     const R=phase*(40+31*l),fade=silverGain*ease(phase*12)*(1-ease((phase-.29)/.71))*(b?1-ease((R-d-3)/24):1)
     if(fade===0||(!b&&hidden(o.x,o.y,R+2)))continue
     if(R<.6)continue
     // The gradient is defined in unit-circle space and follows the growing ring.
     c.save();c.translate(o.x,o.y);c.scale(R,R)
     c.strokeStyle=silver[i]??=silverGradient(k)
     c.lineWidth=(.79+.16*z)/R
     for(let j=0;j<3;j++){
       const r=R-j*(4+phase*4)
       if(r<.6)continue
       c.globalAlpha=(.26-j*.092)*fade*ease(r/4)
       c.beginPath();c.arc(0,0,r/R,0,tau);c.stroke()
       if(!b||r<=d||j===2)continue
       // Huygens rays: |source-hit| + |hit-out| = r, specular at each hit.
       // On a flat wall this is the circle centered at the mirror source.
       c.beginPath();let pen=false
       for(let a=-r;a<=r;a+=.9){
         if(b.sheet&&(s+a<0||s+a>b.L))continue
         const p=b.at(s+a),dx=p.x-o.x,dy=p.y-o.y,len=sqrt(dx*dx+dy*dy)
         if(!upFacing(p)){pen=false;continue}
         const proj=dx*p.n+dy*p.m
         if(len>=r||proj>=0){pen=false;continue}
         const m=(r-len)/len,x=(dx+m*(dx-2*proj*p.n))/R,y=(dy+m*(dy-2*proj*p.m))/R
         if(pen)c.lineTo(x,y);else c.moveTo(x,y)
         pen=true
       }
       c.globalAlpha=fade*(j?.06:.144);c.stroke()
     }
     c.restore()
     if(b&&R>d&&R-d<5){
       const q=b.at(s,1.65),a=silverGain*sin(PI*(R-d)/5)
       glow(q.x,q.y,5,a*.25,'211,233,255');dot(q.x,q.y,.76,a*.86,'#dbeaf9')
     }
   }
 }
 const paint={fluff,clouds,biolum:sea,ripples}[mode]
 return {setWorld, draw(seconds){t=seconds;paint()}}
}
