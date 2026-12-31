// Run the single-file demo's JS with a minimal view adapter. No browser or HID access.
import { readFileSync,writeFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import assert from 'node:assert/strict'
const html = readFileSync(new URL('../demo/glance.html',import.meta.url),'utf8')
const source = html.split('<script>')[1].split('</script>')[0]
const elements=new Map(), stored=new Map()
function id(k) {
  if(!elements.has(k)){
    if(!html.includes('id="'+k+'"') && !/^(cpu|ram|gpu)(Val)?$/.test(k))throw Error(k)
    elements.set(k,{style:{setProperty(k,v){this[k]=v}}})
  }
  return elements.get(k)
}
const storage={getItem:k=>stored.get(k)??null,setItem:(k,v)=>stored.set(k,v)}
const window={addEventListener(){}}
const run=()=>runInNewContext(source+'\n;({art,draw,s,p,step,gauge,terminalKey,batColor,bat,interact})',
 {window,document:{...window,getElementById:id,querySelectorAll:()=>[]},localStorage:storage,setTimeout(){},clearTimeout(){},clearInterval(){}})
let {art,draw,s,p,step,gauge,terminalKey,batColor,bat,interact}=run()
function leds(){
  art()
  return Object.fromEntries([...id('board').innerHTML.matchAll(/data-key="([^"]+)" data-color="([^"]+)"/g)].map(([,key,col])=>[key,col]))
}
const initial=id('board').innerHTML
assert.equal(p.keys.join(','),'ChatGPT,Windows Terminal,영역 캡처,클립보드 기록,음성 입력,Crown')
assert.deepEqual(Array.from({length:6},(_,i)=>terminalKey(i)),['co1','co2','co3','co4','co5','미할당'])
for(const [language,alpha,num] of [['ko','blue','blue'],['en','orange','off'],['unknown','unknown','unknown']]){
  s.lang=language
  const map=leds()
  for(const k of [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ','Space'])assert.equal(map[k],alpha)
  for(const k of "1234567890-=[]\\;',./~")assert.equal(map[k],num)
}
for(let x=0;x<=100;x++){
  s.cpu=s.ram=s.gpu=s.battery=x
  const map=leds(), live=Object.keys(map).filter(k=>k.startsWith('num-')&&map[k]!=='off')
  const target='num-'+Math.min(9,Math.floor(x/10))
  assert.deepEqual(live,[target])
  assert.equal(map[target],x>=70?'blue':x>=40?'yellow':x>=10?'orange':'red')
  for(let i=0;i<12;i++){
    const expected = x<25?['green']:x<50?['green','green']:x<75?['yellow','yellow','yellow']:Array(4).fill('red')
    assert.equal(map['F'+(i+1)],expected[i%4]??'off')
  }
  for(const d of [-1,1]){
    s.vol=x
    step(d)
    const expected=d===1?Math.min(100,x+(x>=10?2:1)):x<=10?Math.max(0,x-1):Math.max(10,x-2)
    assert.equal(s.vol,expected)
  }
}
s.charging=true
const green=leds()
for(let k=0;k<10;k++)assert.equal(green['num-'+k],'green')
assert.equal((id('board').innerHTML.match(/class="flash"/g)||[]).length,10)
for(let flag of [true,false]){
  s.locks.fill(flag);s.host=flag
  for(let profile of ['normal','terminal']){
    s.profile=profile
    const map=leds()
    for(let k of ['Caps','Num','Scroll','Insert'])assert.equal(map[k],flag?'red':'green')
    for(let k=1;k<=6;k++){
      assert.equal(map['G'+k],flag?'green':'red')
      interact({target:{closest:()=>({dataset:{do:'g'+(k-1)}})}})
      const action=profile==='normal'?p.keys[k-1]:terminalKey(k-1)
      assert.equal(id('toast').textContent,`G${k} · ${action}  (모의 동작)`)
    }
  }
}
p.brightness=41
p.keys[5]='미할당'
id('save').onclick()
const restored=run()
assert.equal(restored.p.brightness,41)
assert.equal(restored.p.keys[5],'미할당')
assert.equal(restored.s.charging,false)
stored.set('glance-demo-v1','{bad')
const fallback=run()
assert.equal(fallback.p.brightness,80)
assert.equal(fallback.p.keys[5],'Crown')
if(process.argv.includes('--svg')){
  const image='<svg xmlns="http://www.w3.org/2000/svg" width="1180" height="508" viewBox="0 0 1180 508"><rect width="1180" height="508" fill="#151a22" rx="15"/><text x="25" y="46" fill="#95e8d0" style="font: bold 26px Arial">Glance</text><text x="1155" y="44" text-anchor="end" fill="#dde5f5" style="font: 16px Arial">K100 RGB   /   MX MASTER 3S</text><g transform="translate(25 68)" font-family="Arial,sans-serif" font-weight="bold" font-size="10">'+initial+'</g><text x="26" y="480" fill="#bdc9df" style="font: 16px Arial">CPU 32%　　RAM 61%　　GPU 8%　　 /　　 IME　KO　　 /　　 SSH　ON　　 /　　 MX　84%</text></svg>'
  writeFileSync(new URL('../demo/keyboard.svg',import.meta.url),image)
}
console.log('PASS · demo state, rendered LED map, volume, profile dispatch, local settings')
