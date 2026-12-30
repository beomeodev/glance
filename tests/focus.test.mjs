// Exercise the local browser prompts without a keyboard, HID, or Windows.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const html = readFileSync(new URL('./fixtures/focus.html', import.meta.url), 'utf8').replaceAll('\r\n', '\n')
const nonce = '0123456789abcdef'.repeat(2)
assert.equal(html.split('__GLANCE_NONCE__').length, 2)
assert.match(html, /default-src 'none'/)
assert.match(html, /base-uri 'none'; form-action 'none'/)
assert.match(html, /<textarea id="editor" lang="ko" spellcheck="false" autocomplete="off"[^>]*disabled>/)
assert.doesNotMatch(html, /\b(?:src|href)=|\b(?:fetch|sendBeacon|localStorage|sessionStorage|clipboard|innerHTML|preventDefault|console|value)\b/)
function block(name) {
  const body = html.split('<' + name + '>')[1].split('</' + name + '>')[0]
  const hash = createHash('sha256').update(body).digest('base64')
  assert.ok(html.includes(name + "-src 'sha256-" + hash + "'"), 'CSP hash for ' + name)
  assert.ok(!body.includes('__GLANCE_NONCE__'))
  return body
}
block('style')
const script = block('script')

function fixture(token = nonce) {
  let clock = 50, nextId = 1
  const timers = new Map()
  function tick(ms) {
    clock += ms
    for (const [id, timer] of timers) {
      if (timer.when <= clock && timers.delete(id)) timer.fn()
    }
  }
  function element() {
    const listeners = new Map()
    return {
      dataset: {},
      addEventListener(name, fn) {
        assert.ok(['click', 'blur', 'pagehide', 'keydown', 'visibilitychange'].includes(name))
        listeners.set(name, fn)
      },
      emit(name, extra = {}) { listeners.get(name)({ isTrusted: true, ...extra }) }
    }
  }
  const ids = new Map([...html.matchAll(/id="(\w+)"/g)].map(m => [m[1], element()]))
  const editor = ids.get('editor')
  const window = element()
  const document = Object.assign(element(), {
    documentElement: { dataset: { glance: token } },
    visibilityState: 'visible',
    hasFocus: () => true,
    activeElement: null,
    getElementById: id => ids.get(id)
  })
  editor.focus = () => { document.activeElement = editor }
  runInNewContext(script, {
    document, window, performance: { now: () => clock },
    setTimeout(fn, ms) {
      assert.ok(ms > 0)
      timers.set(++nextId, { fn, when: clock + ms })
      return nextId
    },
    clearTimeout(id) { timers.delete(id) }
  })
  return {
    document, window, editor, tick,
    click(extra) { document.activeElement = editor; editor.emit('click', extra) },
    state(s, seconds) {
      assert.equal(document.title, 'Glance-' + token + '-' + s + ' 브라우저 한영 시험')
      assert.equal(document.documentElement.dataset.state, s)
      assert.equal(editor.disabled, s === 'X0')
      if (seconds !== undefined) assert.equal(ids.get('clock').textContent, seconds + '초')
      if (s === 'X0' || s === 'A3') assert.equal(timers.size, 0)
    }
  }
}

// No keyboard event is needed or interpreted as a language signal.
{
  const f = fixture()
  f.state('W0')
  assert.equal(f.document.activeElement, f.editor) // focus alone never starts a trial
  f.document.activeElement = null
  f.window.emit('blur')
  f.editor.emit('click') // not focused
  f.click({ isTrusted: false })
  f.tick(59999)
  f.state('W0')
  f.click()
  f.state('A0', 6)
  f.tick(5999)
  f.state('A0', 1)
  f.click() // cannot reset the clock
  f.tick(1)
  f.state('A1', 6)
  f.window.emit('keydown', { code: 'Lang1' })
  f.tick(5999)
  f.state('A1', 1)
  f.tick(1)
  f.state('A2', 6)
  f.tick(5999)
  f.state('A2', 1)
  f.tick(1)
  f.state('A3')
  f.click()
  f.tick(60000)
  f.state('A3')
}

for (const interrupt of [
  f => f.window.emit('keydown', { code: 'Escape' }),
  f => f.window.emit('pagehide'),
  f => f.window.emit('blur'),
  f => f.editor.emit('blur'),
  f => { f.document.visibilityState = 'hidden'; f.document.emit('visibilitychange') },
  f => { f.document.activeElement = null; f.tick(1000) },
  f => { f.document.hasFocus = () => false; f.tick(1000) },
  f => f.tick(12000) // missed a whole prompt
]) {
  const f = fixture()
  f.click()
  f.tick(6000)
  interrupt(f)
  f.state('X0')
  f.click()
  f.tick(20000)
  f.state('X0')
}

fixture('invalid').state('X0')
const expired = fixture()
expired.tick(60000)
expired.click()
expired.state('X0')
console.log('PASS · offline IME prompts, CSP, trusted focus, timing, cancellation and expiry')
