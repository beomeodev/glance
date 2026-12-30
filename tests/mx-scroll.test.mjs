// Offline page contract. Inject observations into a minimal DOM, not the OS.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const html = readFileSync(new URL('./fixtures/mx-scroll.html', import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const nonce = '0123456789abcdef'.repeat(2)
assert.equal(html.split('__GLANCE_NONCE__').length, 2)
assert.match(html, /default-src 'none'/)
assert.doesNotMatch(html, /\b(?:src|href)=|fetch\(|sendBeacon|localStorage|preventDefault|scrollBy\(/)
function block(name) {
  const body = html.split('<' + name + '>')[1].split('</' + name + '>')[0]
  const hash = createHash('sha256').update(body).digest('base64')
  assert.ok(html.includes(name + "-src 'sha256-" + hash + "'"), 'CSP hash for ' + name)
  return body
}
block('style')
const js = block('script')
assert.ok(!js.includes('__GLANCE_NONCE__'))

function fixture({ token = nonce, hover = false, focus = true } = {}) {
  let clock = 0, nextId = 1
  const timers = new Map()
  const tick = ms => {
    clock += ms
    for (const [id, timer] of timers) {
      if (timer.when <= clock && timers.delete(id)) timer.fn()
    }
  }
  function element() {
    const listeners = new Map()
    return {
      dataset: {},
      addEventListener(name, fn, options) {
        if (['scroll', 'wheel'].includes(name)) assert.equal(options.passive, true)
        listeners.set(name, fn)
      },
      emit(name, extra = {}) {
        listeners.get(name)({ isTrusted: true, timeStamp: clock, pointerType: 'mouse', ...extra })
      }
    }
  }
  const ids = new Map([...html.matchAll(/id="(\w+)"/g)].map(m => [m[1], element()]))
  const sheet = Object.assign(ids.get('sheet'), {
    scrollWidth: 21000, clientWidth: 1000, matches: selector => hover && selector === ':hover'
  })
  const window = element()
  const document = Object.assign(element(), {
    documentElement: { dataset: { glance: token } },
    visibilityState: 'visible',
    hasFocus: () => focus,
    getElementById: id => ids.get(id)
  })
  runInNewContext(js, {
    document, window,
    setTimeout(fn, ms) { timers.set(++nextId, { fn, when: clock + ms }); return nextId },
    clearTimeout(id) { timers.delete(id) }
  })
  assert.equal(sheet.scrollLeft, 10000)
  return {
    document, window, sheet, tick,
    focus() { focus = true; window.emit('focus') },
    state(s) { assert.equal(document.title, 'Glance-' + token + '-' + s + ' 엄지 가로 휠 시험') },
    enter() { sheet.emit('pointerenter') },
    wheel(deltaX, extra) { sheet.emit('wheel', { deltaX, ...extra }) },
    move(px, extra) { sheet.scrollLeft += px; sheet.emit('scroll', extra) }
  }
}

for (const hover of [false, true]) {
  const f = fixture({ hover })
  f.tick(30000)
  f.state('X0')
  f.enter()
  f.state('X0')
}

for (const sign of [-1, 1]) {
  const f = fixture()
  f.state('W0')
  f.enter()
  f.move(0) // asynchronous notification for the initial centering
  f.state('A0')
  f.wheel(sign * 120)
  f.tick(20)
  f.move(3 * sign)
  f.state('A0')
  f.move(sign)
  f.state(sign < 0 ? 'A1' : 'A2')
  f.wheel(-120 * sign)
  f.move(-8 * sign)
  f.state('A3')
  f.tick(740)
  f.move(-1 * sign)
  f.tick(740)
  f.state('A3')
  f.wheel(0, { deltaY: 1 })
  f.tick(749)
  f.state('A3')
  f.tick(1)
  f.state('A7')
  f.wheel(sign)
  f.state('X7')
}

{
  const f = fixture({ focus: false })
  f.enter()
  f.state('W0')
  f.focus()
  f.wheel(0, { deltaY: 120 })
  f.move(20)
  f.wheel(-1, { isTrusted: false })
  f.move(-20)
  f.state('A0')
  f.wheel(120)
  f.move(-20)
  f.move(10, { isTrusted: false })
  f.tick(800)
  f.move(20)
  f.state('A0')
}

for (const acknowledged of [true, false]) {
  const f = fixture({ hover: true })
  f.state('A0')
  f.wheel(-120)
  if (acknowledged) f.move(-8)
  f.wheel(-120)
  f.state(acknowledged ? 'X1' : 'X0')
}

for (const interrupt of [
  f => f.window.emit('keydown', { key: 'Escape' }),
  f => f.window.emit('pagehide'),
  f => f.window.emit('blur'),
  f => f.window.emit('resize'),
  f => f.sheet.emit('pointerleave'),
  f => f.sheet.emit('pointercancel'),
  f => { f.document.visibilityState = 'hidden'; f.document.emit('visibilitychange') }
]) {
  const f = fixture({ hover: true })
  f.wheel(120)
  f.move(20)
  f.wheel(-120)
  f.move(-20)
  f.state('A3')
  interrupt(f)
  f.enter()
  f.focus()
  f.tick(900)
  f.state('X3')
}
fixture({ token: 'invalid', hover: true }).state('X0')
console.log('PASS · offline MX scroll CSP, focus, signed travel, duplicate rejection, settle and cancellation')
