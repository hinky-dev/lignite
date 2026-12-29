import test from 'node:test';
import assert from 'node:assert/strict';
import {mapNodes,mapLayout,areaAt,areaLabelPoint,connectionEnds,ruleLines,ruleTouches,hostFromNode,adoptEndpoints,areaCaption,nodeStatus,deviceName,ANY_RADIUS,CLEARANCE,CELL,NODE_TOP} from '../src/map.ts';

const now=1_800_000_000;
const config=(extra={})=>({
  networks:[{name:'WAN',kind:'wan'},{name:'LAN',kind:'lan',dhcp:{}},{name:'Guest',kind:'lan',dhcp:null}],
  vpn:{wireguard:[{name:'Roaming',peers:[{name:'Phone',publicKey:'kA=',allowedIps:['10.9.0.2/32']},{name:'Office',publicKey:'kB=',allowedIps:['10.9.0.3/32','192.168.50.0/24']}]}]},
  hosts:[
    {id:'nas',name:'Storage',address:'192.168.11.10',zone:'LAN',mac:'AA:BB:CC:00:00:10',position:[0,0,0]},
    {id:'printer',name:'Printer',address:'192.168.11.30',zone:'LAN',mac:null,position:[0,0,0]},
    {id:'admin',name:'Remote administrator',address:'198.51.100.10',zone:'WAN',mac:null,position:[9,9,9]},
  ],
  ...extra,
});
const device=(mac,address,zone,online,more={})=>({mac,name:null,address,zone,online,lastSeen:online?now:now-7200,addressing:'dhcp',leaseExpires:null,remembered:true,vendor:null,ports:null,portsChecked:null,...more});
const devices=[
  device('aa:bb:cc:00:00:10','192.168.11.10','LAN',true,{name:'nas'}),
  device('aa:bb:cc:00:00:30','192.168.11.30','LAN',false),
  device('aa:bb:cc:00:00:40','192.168.11.40','LAN',true,{name:'laptop',vendor:'Dell Inc.'}),
  device('aa:bb:cc:00:00:41','192.168.11.41','LAN',false,{vendor:'Espressif Inc.'}),
  device('aa:bb:cc:00:00:50','192.168.20.5','Guest',true),
  device('aa:bb:cc:00:00:60',null,null,true),
];
const vpn={tunnels:[{name:'Roaming',peers:[{publicKey:'kA=',latestHandshake:now-30},{publicKey:'kB=',latestHandshake:now-9000}]}]};
const zones=[{name:'WAN',kind:'wan'},{name:'LAN',kind:'lan'},{name:'Guest',kind:'lan'},{name:'Roaming',kind:'vpn'}];
const nodes=mapNodes(config(),devices,vpn,now);
const byId=id=>nodes.find(n=>n.id===id);

test('every shape is a machine: hosts, observed devices and VPN peers, each once',()=>{
  assert.deepEqual(nodes.map(n=>n.id),['nas','printer','admin','device:aa:bb:cc:00:00:40','device:aa:bb:cc:00:00:41','device:aa:bb:cc:00:00:50','peer:Roaming:kA=','peer:Roaming:kB=']);
  // A host and the device with its MAC are one machine, online or not as the router sees it.
  assert.deepEqual([byId('nas').state,byId('nas').name,byId('nas').mac],['online','Storage','aa:bb:cc:00:00:10']);
  // Without a MAC, the address on the same network joins them, and the host learns the MAC.
  assert.deepEqual([byId('printer').state,byId('printer').mac],['offline','aa:bb:cc:00:00:30']);
  // A host the router cannot observe is still a machine, drawn as not observed.
  assert.equal(byId('admin').state,'unseen');
  // Devices seen before stay on the map.
  assert.equal(byId('device:aa:bb:cc:00:00:41').state,'offline');
  // A device on no known network has no area to stand in.
  assert.equal(nodes.some(n=>n.mac==='aa:bb:cc:00:00:60'),false);
  assert.deepEqual([byId('peer:Roaming:kA=').state,byId('peer:Roaming:kB=').state,byId('peer:Roaming:kB=').address],['online','offline','10.9.0.3']);
});

test('a peer that is also a configured host is drawn once, and no status means never seen',()=>{
  const c=config();c.hosts.push({id:'phone',name:'My phone',address:'10.9.0.2',zone:'Roaming',mac:null,position:[0,0,0]});
  const list=mapNodes(c,[],vpn,now);
  assert.equal(list.filter(n=>n.zone==='Roaming').length,2);
  assert.deepEqual([list.find(n=>n.id==='phone').state,list.find(n=>n.id==='phone').kind],['online','host']);
  assert.equal(mapNodes(config(),[],null,now).find(n=>n.id==='peer:Roaming:kA=').state,'unseen');
  assert.equal(mapNodes({...config(),vpn:{wireguard:[{name:'T',peers:[{name:'',publicKey:'k',allowedIps:['10.0.0.0/24']}]}]}},[],null,now).at(-1).address,null);
});

test('names for machines nobody named',()=>{
  assert.equal(deviceName({name:'nas',vendor:'Synology',address:'1.2.3.4',mac:'m'}),'nas');
  assert.equal(deviceName({name:null,vendor:'Espressif Inc.',address:'1.2.3.4',mac:'m'}),'Espressif Inc. device');
  assert.equal(deviceName({name:null,vendor:'Private address',address:'1.2.3.4',mac:'m'}),'1.2.3.4');
  assert.equal(deviceName({name:null,vendor:null,address:null,mac:'aa:bb'}),'aa:bb');
  assert.equal(byId('device:aa:bb:cc:00:00:41').name,'Espressif Inc. device');
});

const layout=mapLayout(zones,nodes);
const inside=(p,a)=>Math.abs(p[0]-a.x)<a.w/2&&Math.abs(p[2]-a.z)<a.d/2;

test('areas are networks: none overlap, none cover the router, local ones in front',()=>{
  const areas=Object.values(layout.areas);
  assert.deepEqual(areas.map(a=>a.zone).sort(),['Guest','LAN','Roaming','WAN']);
  for(const a of areas){
    assert.ok(Math.abs(a.z)-a.d/2>=CLEARANCE-1e-9,`${a.zone} leaves the router clear`);
    for(const b of areas) if(a!==b) assert.ok(Math.abs(a.x-b.x)>=(a.w+b.w)/2||Math.abs(a.z-b.z)>=(a.d+b.d)/2,`${a.zone} and ${b.zone} overlap`);
  }
  assert.ok(layout.areas.LAN.z>0&&layout.areas.Guest.z>0&&layout.areas.WAN.z<0&&layout.areas.Roaming.z<0);
  assert.equal(areaAt(layout.areas.LAN.x,layout.areas.LAN.z,layout),'LAN');
  assert.equal(areaAt(0,0,layout),undefined);
  assert.equal(layout.bounds.minX<=layout.areas.WAN.x-layout.areas.WAN.w/2&&layout.bounds.maxZ>=layout.areas.LAN.z+layout.areas.LAN.d/2,true);
});

test('every machine stands inside its own network, apart from the others and clear of the name',()=>{
  for(const n of nodes){
    const p=layout.nodes[n.id],a=layout.areas[n.zone];
    assert.ok(p&&inside(p,a),`${n.id} is inside ${n.zone}`);
    const label=areaLabelPoint(a);
    assert.ok(inside(label,a)&&Math.abs(label[2]-p[2])>.6,`${n.id} is clear of the name of ${n.zone}`);
  }
  const lan=nodes.filter(n=>n.zone==='LAN').map(n=>layout.nodes[n.id]);
  for(const a of lan) for(const b of lan) if(a!==b) assert.ok(Math.hypot(a[0]-b[0],a[2]-b[2])>=CELL-1e-9);
  // Address order, so a machine keeps its place while others come and go offline.
  assert.ok(layout.nodes.nas[0]<layout.nodes.printer[0]&&layout.nodes.printer[0]<layout.nodes['device:aa:bb:cc:00:00:40'][0]);
});

test('an area grows with its machines and many networks still do not collide',()=>{
  const many=Array.from({length:120},(_,i)=>({id:`d${i}`,kind:'device',host:null,mac:null,name:`d${i}`,address:`192.168.11.${i+2}`,zone:'LAN',state:'online',lastSeen:null,vendor:null}));
  const big=mapLayout(zones,many);
  assert.ok(big.areas.LAN.w>layout.areas.LAN.w&&big.areas.LAN.d>layout.areas.LAN.d);
  assert.equal(new Set(many.map(n=>big.nodes[n.id].join(','))).size,120);
  for(const n of many) assert.ok(inside(big.nodes[n.id],big.areas.LAN));
  const names=['WAN','WAN2','A','B','C','D','E','F','G','VPN1','VPN2','VPN3'];
  const wide=mapLayout(names.map(name=>({name,kind:name.startsWith('WAN')?'wan':name.startsWith('VPN')?'vpn':'lan'})),[]);
  const areas=Object.values(wide.areas);
  assert.equal(areas.length,names.length);
  for(const a of areas) for(const b of areas) if(a!==b) assert.ok(Math.abs(a.x-b.x)>=(a.w+b.w)/2||Math.abs(a.z-b.z)>=(a.d+b.d)/2);
  assert.deepEqual(mapLayout([],[]).areas,{});
});

const rule=(id,source,destination,more={})=>({id,name:id,source,destination,protocol:'Any',port:'Any',action:'Allow',enabled:true,...more});

test('lines are rules: a machine end is the machine, a network end is on that network\'s border',()=>{
  const rules=[rule('lan-out','LAN','WAN'),rule('nas-in','WAN','LAN',{sourceHost:'admin',destinationHost:'nas'}),rule('second','LAN','WAN'),rule('any','Any','Guest'),rule('self','LAN','LAN'),rule('gone','Nowhere','LAN'),rule('lost-host','LAN','WAN',{sourceHost:'no-such-host'})];
  const lines=ruleLines(rules,layout);
  assert.deepEqual(lines.map(l=>l.rule.id),['lan-out','nas-in','second','any','self','lost-host']);
  const [out,hostLine,second,any,self,lost]=lines;
  const onBorder=(p,a)=>Math.abs(p[0]-a.x)<=a.w/2&&Math.abs(p[2]-a.z)<=a.d/2&&(Math.abs(Math.abs(p[0]-a.x)-a.w/2)<.4||Math.abs(Math.abs(p[2]-a.z)-a.d/2)<.4);
  assert.ok(onBorder(out.a,layout.areas.LAN)&&onBorder(out.b,layout.areas.WAN));
  assert.deepEqual(hostLine.a,[layout.nodes.admin[0],NODE_TOP,layout.nodes.admin[2]]);
  assert.deepEqual(hostLine.b,[layout.nodes.nas[0],NODE_TOP,layout.nodes.nas[2]]);
  // Two rules between the same networks share ends and take separate lanes.
  assert.deepEqual([out.lane,second.lane,hostLine.lane],[0,1,0]);
  assert.deepEqual(second.a,out.a);
  // "Any network" is the ring around the router.
  assert.ok(Math.abs(Math.hypot(any.a[0],any.a[2])-ANY_RADIUS)<1e-9&&onBorder(any.b,layout.areas.Guest));
  assert.deepEqual(self.a,self.b);
  // A rule naming a host the map does not have falls back to the host's network.
  assert.deepEqual(lost.a,out.a);
  assert.equal(connectionEnds('zone:LAN','zone:Nowhere',layout),null);
  // A machine to its own network: the line leaves the machine and lands on the border, not on itself.
  const own=connectionEnds('nas','zone:LAN',layout);
  assert.ok(onBorder(own.b,layout.areas.LAN)&&Math.hypot(own.a[0]-own.b[0],own.a[2]-own.b[2])>.3);
});

test('selecting something picks out the rules about it',()=>{
  const out=rule('o','LAN','WAN'),host=rule('h','WAN','LAN',{sourceHost:'admin',destinationHost:'nas',sourceAddress:'198.51.100.10',destinationAddress:'192.168.11.10'}),guest=rule('g','Guest','WAN'),any=rule('a','Any','Guest');
  assert.deepEqual([out,host,guest,any].map(r=>ruleTouches(r,'zone:LAN',nodes)),[true,true,false,true]);
  assert.deepEqual([out,host,guest,any].map(r=>ruleTouches(r,'nas',nodes)),[true,true,false,true]);
  // A rule for one host is not about its neighbour, though the network's rules are.
  assert.deepEqual([out,host].map(r=>ruleTouches(r,'printer',nodes)),[true,false]);
  assert.equal(ruleTouches(rule('addr','LAN','WAN',{sourceAddress:'192.168.11.30'}),'printer',nodes),true);
  assert.equal(ruleTouches(out,'no-such-node',nodes),false);
});

test('a device a rule names becomes a host, with its address reserved where the network hands them out',()=>{
  const laptop=hostFromNode(byId('device:aa:bb:cc:00:00:40'),['LAN']);
  assert.deepEqual(laptop,{id:'device:aa:bb:cc:00:00:40',name:'laptop',address:'192.168.11.40',zone:'LAN',mac:'aa:bb:cc:00:00:40',position:[0,0,0]});
  assert.equal(hostFromNode(byId('device:aa:bb:cc:00:00:50'),['LAN']).mac,null,'no reservation on a network without a DHCP server');
  assert.equal(hostFromNode(byId('nas'),['LAN']),null,'already a host');
  assert.equal(hostFromNode({...byId('peer:Roaming:kA='),address:null},[]),null,'nothing to match without an address');
  const hosts=config().hosts,candidates=[laptop,hostFromNode(byId('peer:Roaming:kA='),['LAN'])];
  let n=0;const id=()=>`new-${++n}`;
  const drawn=rule('r','LAN','Roaming',{sourceHost:laptop.id,destinationHost:'peer:Roaming:kA=',sourceAddress:'192.168.11.40',destinationAddress:'10.9.0.2'});
  const {rule:saved,added}=adoptEndpoints(drawn,hosts,candidates,id);
  assert.deepEqual(added.map(h=>[h.id,h.address,h.mac]),[['new-1','192.168.11.40','aa:bb:cc:00:00:40'],['new-2','10.9.0.2',null]]);
  assert.deepEqual([saved.sourceHost,saved.destinationHost,saved.source,saved.destination],['new-1','new-2','LAN','Roaming']);
  assert.equal(drawn.sourceHost,laptop.id,'the rule being edited is not changed in place');
  // Hosts and whole networks are left as they are; one machine named twice is added once.
  const plain=rule('p','LAN','WAN',{sourceHost:'nas'});
  assert.deepEqual(adoptEndpoints(plain,hosts,candidates,id),{rule:plain,added:[]});
  assert.equal(adoptEndpoints(rule('t','LAN','LAN',{sourceHost:laptop.id,destinationHost:laptop.id}),hosts,candidates,id).added.length,1);
  // An address a host already has is that host.
  const twin={...laptop,id:'device:other',address:'192.168.11.10'};
  assert.deepEqual(adoptEndpoints(rule('u','LAN','WAN',{sourceHost:'device:other'}),hosts,[twin],id).rule.sourceHost,'nas');
});

test('captions and status in words',()=>{
  assert.equal(areaCaption('lan',nodes.filter(n=>n.zone==='LAN')),'4 devices · 2 online');
  assert.equal(areaCaption('lan',[byId('device:aa:bb:cc:00:00:50')]),'1 device · 1 online');
  assert.equal(areaCaption('lan',[]),'No devices seen');
  assert.equal(areaCaption('wan',[]),'Internet');
  assert.equal(areaCaption('wan',[byId('admin')]),'Internet · 1 host');
  assert.equal(areaCaption('vpn',nodes.filter(n=>n.zone==='Roaming')),'VPN tunnel · 1 of 2 connected');
  assert.equal(nodeStatus(byId('nas'),now),'Online');
  assert.equal(nodeStatus(byId('printer'),now),'Offline · seen 2 h ago');
  assert.equal(nodeStatus(byId('admin'),now),'Not observed by the router');
  assert.equal(nodeStatus(byId('peer:Roaming:kA='),now),'Connected');
  assert.equal(nodeStatus({...byId('peer:Roaming:kA='),state:'unseen'},now),'Never connected');
});

import {nodeShape,NODE_BASE} from '../src/map.ts';

test('each kind of device has its own shape, and a rule\'s line meets the top of it',()=>{
  const kinds=['phone','tablet','computer','tv','speaker','printer','console','storage','camera','network','iot'];
  const shapes=kinds.map(k=>JSON.stringify(nodeShape(k)));
  assert.equal(new Set(shapes).size,kinds.length,'no two kinds look the same');
  const plain=JSON.stringify(nodeShape(null));
  assert.ok(!shapes.includes(plain),'a known kind never looks like an unknown one');
  assert.equal(JSON.stringify(nodeShape('other')),plain);
  assert.equal(JSON.stringify(nodeShape('something new')),plain);
  // Every shape fits in its cell, so neighbours never touch.
  for(const k of [...kinds,null]){const s=nodeShape(k);assert.ok(s.w<CELL-.3&&s.d<CELL-.3&&s.h>0&&s.h<=.6,`${k}`)}
  assert.equal(NODE_TOP,NODE_BASE+nodeShape(null).h);
  // The device list's kind reaches the map, for found devices and for hosts alike.
  const typed=mapNodes(config(),[device('aa:bb:cc:00:00:10','192.168.11.10','LAN',true,{kind:'storage',detail:'DS220+'}),device('aa:bb:cc:00:00:40','192.168.11.40','LAN',true,{kind:'tv'}),device('aa:bb:cc:00:00:41','192.168.11.41','LAN',true)],null,now);
  const of=id=>typed.find(n=>n.id===id);
  assert.deepEqual([of('nas').type,of('nas').detail,of('device:aa:bb:cc:00:00:40').type,of('device:aa:bb:cc:00:00:41').type,of('printer').type,of('peer:Roaming:kA=').type],['storage','DS220+','tv',null,null,null]);
  const l=mapLayout(zones,typed);
  assert.equal(l.tops.nas,NODE_BASE+nodeShape('storage').h);
  assert.equal(l.tops['device:aa:bb:cc:00:00:41'],NODE_TOP);
  const line=ruleLines([{id:'r',name:'r',source:'LAN',destination:'LAN',sourceHost:'nas',destinationHost:'device:aa:bb:cc:00:00:40',protocol:'Any',port:'Any',action:'Allow',enabled:true}],l)[0];
  assert.deepEqual([line.a[1],line.b[1]],[l.tops.nas,NODE_BASE+nodeShape('tv').h]);
});

import {sameNodes} from '../src/map.ts';

test('a list that would draw the same map is not a new one',()=>{
  const later=mapNodes(config(),devices.map(d=>d.online?{...d,lastSeen:now+5}:d),vpn,now+5);
  assert.equal(sameNodes(nodes,later),true,'an online machine heard from again changes nothing on the map');
  const change=edit=>mapNodes(config(),devices.map((d,i)=>i===2?{...d,...edit}:d),vpn,now);
  assert.equal(sameNodes(nodes,change({online:false,lastSeen:now-60})),false,'going offline does');
  assert.equal(sameNodes(nodes,change({kind:'tv'})),false,'so does a kind becoming known');
  assert.equal(sameNodes(nodes,change({name:'studio'})),false);
  assert.equal(sameNodes(nodes,change({zone:'Guest'})),false);
  // When an offline machine was last seen is shown, so that counts.
  const offline=mapNodes(config(),devices.map((d,i)=>i===3?{...d,lastSeen:now-9000}:d),vpn,now);
  assert.equal(sameNodes(nodes,offline),false);
  assert.equal(sameNodes(nodes,nodes.slice(1)),false);
  assert.equal(sameNodes([],[]),true);
});
