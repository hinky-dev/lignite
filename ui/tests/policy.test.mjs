import test from 'node:test';
import assert from 'node:assert/strict';
import {covers,evaluate,initialRules,shadowed} from '../src/policy.ts';
import {starterHosts,ruleFromConnection,validIPv4,validPort,validPortSpec,validCidr,validMac,zonesOf} from '../src/topology.ts';

const zones=['WAN','LAN','Guest','IoT'];
const connect=(a,b,hosts=starterHosts)=>ruleFromConnection(a,b,hosts,zones);

test('topology connections retain exact endpoint addresses',()=>{const r=connect('remote-admin','app-server');assert.equal(r.source,'WAN');assert.equal(r.sourceAddress,'198.51.100.10');assert.equal(r.destinationAddress,'192.168.10.20');assert.equal(r.destinationHost,'app-server')});
test('a host allowance cannot allow another source or destination',()=>{const r=connect('remote-admin','app-server');assert.equal(covers(r,{...r,sourceAddress:'198.51.100.11'}),false);assert.equal(covers(r,{...r,destinationAddress:'192.168.10.30'}),false);assert.equal(covers(r,r),true)});
test('zone simulator does not broaden host-specific policies',()=>{const r=connect('remote-admin','app-server');assert.equal(evaluate([r],'WAN','LAN','TCP','443'),undefined)});
test('zone-wide deny shadows matching host allowance',()=>{const r=connect('remote-admin','app-server');const block={...r,id:'block',action:'Block',sourceHost:undefined,destinationHost:undefined,sourceAddress:undefined,destinationAddress:undefined,protocol:'Any',port:'Any'};assert.equal(shadowed([block,r],1)?.id,'block');assert.equal(shadowed([r,block],1),undefined)});
test('disabled rules cannot decide a connection',()=>{const r=connect('remote-admin','app-server');assert.equal(covers({...r,enabled:false},r),false)});
test('DNAT matches retain public endpoint scope',()=>{const r={...connect('remote-admin','app-server'),nat:{publicAddress:'203.0.113.24',publicPort:'8443'}};assert.equal(covers(r,{...r,nat:{...r.nat,publicPort:'443'}}),false);assert.equal(covers(r,{...r,nat:undefined}),false);assert.equal(covers(r,r),true)});
test('original first-match and shadow behavior is preserved',()=>{assert.equal(shadowed(initialRules,4)?.id,'03');assert.equal(evaluate(initialRules,'Guest','LAN','TCP','443')?.action,'Block');assert.equal(evaluate(initialRules,'IoT','LAN','TCP','443'),undefined)});
test('host and port validation reject malformed values',()=>{for(const ip of ['999.1.1.1','1.2.3','1.2.3.4/24','01.2.3.4','hello'])assert.equal(validIPv4(ip),false);assert.equal(validIPv4('198.51.100.25'),true);for(const port of ['0','65536','22x','-1'])assert.equal(validPort(port),false);assert.equal(validPort('443'),true)});

test('a host rule keeps its host; a network endpoint stays network-wide',()=>{const rule=connect('remote-admin','zone:Guest');assert.equal(rule.source,'WAN');assert.equal(rule.sourceAddress,'198.51.100.10');assert.equal(rule.destination,'Guest');assert.equal(rule.destinationHost,undefined);const r=connect('zone:Guest','zone:WAN');assert.equal(r.sourceAddress,undefined);assert.equal(r.destinationAddress,undefined);assert.equal(connect('zone:Any','zone:LAN').source,'Any')});

test('zones come from networks and VPN tunnels; unknown endpoints are rejected',()=>{const config={networks:[{name:'WAN',kind:'wan'},{name:'Home',kind:'lan'}],vpn:{wireguard:[{name:'Roaming'}]}};assert.deepEqual(zonesOf(config),[{name:'WAN',kind:'wan'},{name:'Home',kind:'lan'},{name:'Roaming',kind:'vpn'}]);assert.deepEqual(zonesOf(null),[]);assert.throws(()=>connect('zone:Nowhere','zone:LAN'));assert.throws(()=>connect('ghost','zone:LAN'));const r=ruleFromConnection('zone:Roaming','zone:Home',[],['WAN','Home','Roaming']);assert.equal(r.source,'Roaming');assert.equal(r.destination,'Home');assert.equal(r.log,false)});
test('port ranges, CIDRs and MAC addresses are validated',()=>{for(const ok of ['Any','443','8000-8100'])assert.equal(validPortSpec(ok),true);for(const bad of ['any','0','90-80','80-80','1-2-3','80-','x'])assert.equal(validPortSpec(bad),false);assert.equal(validCidr('192.168.10.1/24'),true);for(const bad of ['192.168.10.1','192.168.10.1/33','1.2.3/24','1.2.3.4/'])assert.equal(validCidr(bad),false);assert.equal(validMac('aa:bb:cc:00:11:22'),true);assert.equal(validMac('aa:bb:cc:00:11'),false)});
